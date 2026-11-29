#!/usr/bin/env python3
"""Build the read-only named-record query catalog from one FlyBase release."""

import argparse
import gzip
import hashlib
import json
import math
import os
from pathlib import Path
import re
import sqlite3
import tempfile
from collections import Counter
from decimal import Decimal, InvalidOperation

from query_gbrowse_catalog import EXON_FIELD, build_gbrowse_exons
from query_go_catalog import build_go_catalog

CLASSES = {
    b"genes__all__main": ("gene", "fbgn"),
    b"alleles__all__main": ("allele", "fbal"),
    b"insertions__all__main": ("insertion", "fbti"),
    b"transcripts__all__main": ("transcript", "fbtr"),
    b"polypeptides__all__main": ("polypeptide", "fbpp"),
    b"aberrations__all__main": ("aberration", "fbab"),
    b"balancers__all__main": ("balancer", "fbba"),
    b"natural_transposons__all__main": ("natural_transposon", "fbte"),
    b"sequence_features__all__main": ("sequence_feature", "fbsf"),
    b"pubs__all__main": ("reference", "fbrf"),
    b"stocks__all__main": ("stock", "fbst"),
    b"clones__all__main": ("clone", "fbcl"),
    b"libraries__all__main": ("library", "fblc"),
    b"constructs__all__main": ("construct", "fbtp"),
}
BASE_COLUMNS = (
    "id", "species", "symbol", "name", "annotation_symbol", "feature_type", "location_arm",
    "location_min", "location_max", "location_strand", "associated_gene", "associated_gene_id",
    "mutagen",
)
DATA = Path(__file__).resolve().parents[1] / "mcp/data"
CREATE = re.compile(rb"CREATE TABLE `([a-z_]+)` \(")
COLUMN = re.compile(rb"\s+`([a-z_0-9]+)` ")
INSERT = re.compile(rb"INSERT INTO `([a-z_]+)` VALUES ")
SQL_NAME = rb"(?:`[^`]+`|[A-Za-z_][A-Za-z_0-9]*)"
WRITE_TABLE = re.compile(
    rb"[ \t]*(?:INSERT|REPLACE)(?:[ \t]+(?:LOW_PRIORITY|DELAYED|HIGH_PRIORITY|IGNORE))*"
    rb"[ \t]+(?:INTO[ \t]+)?(?:" + SQL_NAME + rb"[ \t]*\.[ \t]*)?"
    rb"(" + SQL_NAME + rb")(?:[ \t(]|$)", re.I
)
TOKEN = re.compile(rb"'(?:[^'\\]++|\\.)*+'|[^,'() \t\r\n]+")
ESCAPE = re.compile(rb"\\(.)", re.S)
MY_ESCAPES = dict(zip(b"0bnrtZ", (b"\0", b"\b", b"\n", b"\r", b"\t", b"\x1a")))
RELATION = re.compile(r"<fbsym>(FBgn[0-9]{7,10}) == ([^<>]+)</fbsym>")
RELATED_IDS = re.compile(r"<fbsym>(FB[a-z]{2}[0-9]{7,10}) == (?:(?!</?fbsym>)[\s\S])+</fbsym>")
RELEASE = re.compile(rb"-- Host: [^\r\n]+[ \t]+Database: (FB[0-9]{4}_[0-9]{2})\r?$")

SCHEMA = DATA / "query_records_schema.sql"
WEBSITE_SPECIES = DATA / "query_records_website_species.txt"


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def skip_spaces(line, index):
    while index < len(line) and line[index] in b" \t":
        index += 1
    return index


def rows(line, start):
    pos = skip_spaces(line, start)
    while True:
        if line[pos:pos+1] != b"(":
            raise ValueError("expected FlyMart tuple opening delimiter")
        pos = skip_spaces(line, pos + 1)
        row = []
        while True:
            match = TOKEN.match(line, pos)
            if match is None:
                raise ValueError("invalid cell in FlyMart tuple")
            row.append(match[0])
            pos = skip_spaces(line, match.end())
            delimiter = line[pos:pos+1]
            pos = skip_spaces(line, pos + 1)
            if delimiter == b")":
                break
            if delimiter != b",":
                raise ValueError("expected FlyMart cell delimiter")
        yield row
        delimiter = line[pos:pos+1]
        if delimiter == b";" and not line[pos+1:].strip():
            return
        if delimiter != b",":
            raise ValueError("expected FlyMart tuple separator or statement terminator")
        pos = skip_spaces(line, pos + 1)


def cell(token):
    if token == b"NULL":
        return None
    if not token.startswith(b"'"):
        text = token.decode("ascii")
        return Decimal(text) if any(c in text for c in ".eE") else int(text)
    return ESCAPE.sub(lambda match: MY_ESCAPES.get(match[1][0], match[1]), token[1:-1]).decode("utf-8")


def verified_ui(root, release):
    manifest = json.loads((root / "query-ui.json").read_bytes())
    if (manifest["schema"], manifest["scope"], manifest["complete"], manifest["release"]) != (
        1, "complete-query-ui", True, release
    ):
        raise ValueError("QueryBuilder UI bundle release, scope or schema mismatch")
    entries = {entry["file"]: entry for entry in manifest["files"]}
    if len(entries) != len(manifest["files"]):
        raise ValueError("duplicate QueryBuilder UI manifest paths")
    return entries


def checked_ui_file(root, entries, name):
    payload = (root / name).read_bytes()
    digest = hashlib.sha256(payload).hexdigest()
    entry = entries[name]
    if entry["bytes"] != len(payload) or entry["sha256"] != digest:
        raise ValueError(f"invalid QueryBuilder UI file checksum for {name}")
    return payload, digest


def check_source_mapping(dataset, source, actual, expected):
    if actual != expected:
        raise ValueError(f"{dataset}-{source} source mapping changed: {actual!r} != {expected!r}")


def insert_unique_selector(fields, selector, value, dataset):
    key = selector.upper()
    if key in fields:
        raise ValueError(f"duplicate QueryBuilder selector {dataset}-{key}")
    fields[key] = value


def field_layout(args, entries):
    content, _ = checked_ui_file(args.query_ui, entries, "fields.json")
    scoped = {db for _, db in CLASSES.values()}
    ui = {}
    for dataset in json.loads(content)["datasets"]:
        prefix = dataset["dataset"].lower()
        if prefix not in scoped:
            continue
        if prefix in ui:
            raise ValueError(f"duplicate QueryBuilder UI dataset {prefix}")
        fields = {}
        for row in dataset["fields"]:
            group, _, raw_selector = row["field"].partition("-")
            if group.lower() != prefix or not raw_selector:
                raise ValueError(f"invalid QueryBuilder UI selector {row['field']}")
            insert_unique_selector(fields, raw_selector, row, prefix)
        ui[prefix] = fields

    native = json.loads(args.query_fields.read_bytes())
    if (native["release"], native["schema"], native["scope"]) != (
        args.release, 1, "complete-enabled-query-fields"
    ):
        raise ValueError("incompatible native query field catalog")
    by_db = {}
    for entry in native["files"]:
        if not entry["name"].endswith("-fields.fbsql"):
            continue
        db = entry["name"].removesuffix("-fields.fbsql")
        db = db.lower()
        if db not in scoped:
            continue
        payload = bytes.fromhex(entry["hex"])
        if hashlib.sha256(payload).hexdigest() != entry["sha256"] or db in by_db:
            raise ValueError(f"invalid native query field metadata for {db}")
        by_db[db] = {}
        for line in payload.decode("ascii").splitlines():
            selector, column, kind = line.split("\t")
            insert_unique_selector(by_db[db], selector, (column.lower(), kind), db)

    prefixes = {record_class: db for record_class, db in CLASSES.values()}
    aliases = {}
    selectable = {}
    for text in (DATA / "query_records_fields.tsv").read_text().splitlines():
        if text.startswith("#"):
            continue
        (record_class, selector, source, mode, storage, label, dictionary,
         expected_column, expected_kind) = text.split("\t")
        dataset = prefixes[record_class]
        ui_entry = ui[dataset][source]
        label = label or ui_entry["name"]
        label = re.sub(r"^(?:Symbol|Text|CV(?:-like)?|Map):\s*", "", label)
        column, source_kind = by_db[dataset][source]
        check_source_mapping(dataset, source, (column, source_kind), (expected_column, expected_kind))
        if mode == "numeric" and source_kind not in ("int", "digital"):
            raise ValueError(f"{dataset}-{source} is not a numeric website field")
        if mode == "integer_text" and source_kind != "text":
            raise ValueError(f"{dataset}-{source} is not a text-compared website field")
        if mode == "id" and (source_kind != "id" or column != "fbid_key"):
            raise ValueError(f"{dataset}-{source} is not a primary identifier")
        fields = selectable.setdefault(record_class, {})
        if selector in fields or (storage == "base" and selector not in BASE_COLUMNS):
            raise ValueError(f"invalid MCP field {record_class}/{selector}")
        fields[selector] = (column, source, mode, storage, label)
        if dictionary not in ("yes", "no"):
            raise ValueError(f"invalid dictionary option for {record_class} {selector}")
        if dictionary == "yes":
            if (record_class, source) in aliases:
                raise ValueError(f"duplicate dictionary source for {record_class} {source}")
            aliases[record_class, source] = selector
    known = [(cls, field.lower()) for cls, ds in prefixes.items() for field in ui[ds]]
    return selectable, aliases, known


def numeric_cell(value, selector, identifier):
    decimal = selector in ("inserted_element_size", "predicted_mw", "theoretical_pi")
    error = f"invalid numeric cell for {identifier} {selector}: {value!r}"
    if not decimal:
        if not isinstance(value, int) or not -(2**31) <= value < 2**31:
            raise ValueError(error)
        return value
    try:
        exact = Decimal(value)
    except (InvalidOperation, TypeError) as cause:
        raise ValueError(error) from cause
    if not exact.is_finite():
        raise ValueError(error)
    converted = float(exact)
    # Queries compare to integer thresholds, so retain which integers are
    # below, equal to, and above the exact deposited decimal.
    if (not math.isfinite(converted) or math.floor(exact) != math.floor(converted)
            or math.ceil(exact) != math.ceil(converted)):
        raise ValueError(f"{error}; conversion changes integer comparisons")
    return converted


def row_values(record_class, prefix, raw, layout, specs):
    identifier = cell(raw[layout["fbid_key"]])
    species = None if record_class == "reference" else cell(raw[layout["species_abbreviation"]])
    symbol = None if record_class in ("reference", "stock") else cell(raw[layout["symbol"]])
    id_prefix = "FB(?:mc|ms|tp)" if record_class == "construct" else "FB" + prefix[2:]
    if not isinstance(identifier, str) or not re.fullmatch(id_prefix + r"[0-9]{7,10}", identifier):
        raise ValueError(f"invalid {record_class} identifier {identifier}")
    if record_class != "reference" and (
        not isinstance(species, str) or not species.isascii() or not species
        or species != species.strip() or species.lower() == "all"
    ):
        raise ValueError(f"invalid species for {identifier}")
    if record_class not in ("reference", "stock") and (not isinstance(symbol, str) or not symbol.strip()):
        raise ValueError(f"invalid symbol for {identifier}")

    has_scalar_symbol = record_class in ("clone", "library", "construct")
    if has_scalar_symbol and ("\r" in symbol or "\n" in symbol):
        raise ValueError(f"invalid multiline symbol for {identifier}")

    base = {"id": identifier, "species": species, "symbol": symbol}
    named = []
    populated = []
    relation = None
    for selector, (column, _, mode, storage, _) in specs.items():
        if storage == "base" and selector in base:
            if base[selector] is not None:
                populated.append(selector)
            continue
        value = cell(raw[layout[column]])
        if column == "associated_gene" and storage == "base":
            relation = relation or (RELATION.fullmatch(value) if isinstance(value, str) else None)
            if relation is None:
                raise ValueError(f"invalid associated-gene cell for {identifier}")
            gene_id, gene_symbol = relation.groups()
            value = gene_id if selector == "associated_gene_id" else gene_symbol
        if value is not None and mode == "numeric":
            value = numeric_cell(value, selector, identifier)
        if value is not None and mode == "integer_text":
            # The native text predicate uses the decimal spelling of an integer column.
            if not isinstance(value, int):
                raise ValueError(f"invalid integer source for {identifier} {selector}")
            value = str(value)
        if value is not None and mode != "numeric" and (
            not isinstance(value, str) or (storage == "base" and not value.strip())
        ):
            raise ValueError(f"invalid text cell for {identifier} {selector}")
        if has_scalar_symbol and mode == "symbol" and value is not None and ("\r" in value or "\n" in value):
            raise ValueError(f"invalid multiline symbol for {identifier} {selector}")
        if mode in ("line_label", "symbol_list", "id_list", "word_list", "external_id_list") and value is not None and (
            "\r" in value or any(not line.strip() for line in value.split("\n"))
        ):
            raise ValueError(f"invalid line entries for {identifier} {selector}")
        if mode == "linked" and value is not None:
            # Only canonical tagged IDs are link members. Preserve field presence
            # even when the source contains no tagged member.
            value = "\n".join(dict.fromkeys(RELATED_IDS.findall(value)))
        if storage == "base":
            base[selector] = value
        elif value is not None:
            named.append((identifier, selector, value))
        if value is not None:
            populated.append(selector)
    return (record_class, *(base.get(name) for name in BASE_COLUMNS)), named, populated


def scoped_insert(line):
    target = WRITE_TABLE.match(line)
    if target is None or (table := target[1].strip(b"`").lower()) not in CLASSES:
        return None
    match = INSERT.match(line)
    if match is None or match[1] != table:
        raise ValueError(f"unsupported FlyMart insert syntax for {table.decode('ascii')}")
    return match


def records(db, source, release, metadata):
    layouts = {}
    class_counts = dict.fromkeys(metadata, 0)
    populated = {record_class: Counter() for record_class in metadata}
    complete = set()
    release_seen = False
    with gzip.open(source, "rb") as dump:
        creating = active = None
        for line in dump:
            if not release_seen and (match := RELEASE.match(line)):
                if match[1].decode() != release:
                    raise ValueError("FlyMart dump release does not match requested release")
                release_seen = True
            if creating is not None:
                if match := COLUMN.match(line):
                    layout = layouts[creating]
                    layout[match[1].decode()] = len(layout)
                elif line.startswith(b")"):
                    creating = None
                continue
            if (match := CREATE.match(line)) and match[1] in CLASSES:
                creating = match[1]
                if creating in layouts:
                    raise ValueError("duplicate FlyMart query table")
                layouts[creating] = {}
                continue
            if line.startswith(b"UNLOCK TABLES;") and active is not None:
                complete.add(active)
                active = None
            match = scoped_insert(line)
            if match is None:
                continue
            table = match[1]
            if not release_seen or table in complete or active not in (None, table):
                raise ValueError("unexpected FlyMart query table order")
            active = table
            record_class, prefix = CLASSES[table]
            layout = layouts[table]
            specs = metadata[record_class]
            base_rows = []
            named_rows = []
            for row in rows(line, match.end()):
                if len(row) != len(layout):
                    raise ValueError("FlyMart dump row does not match table schema")
                base, values, fields = row_values(record_class, prefix, row, layout, specs)
                base_rows.append(base)
                named_rows.extend(values)
                populated[record_class].update(fields)
            db.executemany("insert into records (data_class," + ",".join(BASE_COLUMNS)
                           + ") values (?,?,?,?,?,?,?,?,?,?,?,?,?,?)", base_rows)
            db.executemany("insert into named_values values (?,?,?)", named_rows)
            class_counts[record_class] += len(base_rows)
    if complete != CLASSES.keys() or not all(class_counts.values()):
        raise ValueError("incomplete FlyMart query record tables")
    for record_class, specs in metadata.items():
        for selector, (_, source, _, _, label) in specs.items():
            count = populated[record_class][selector]
            if not count:
                raise ValueError(f"{record_class} {selector} is unpopulated in this release")
            db.execute("insert into field_catalog values (?,?,?,?,?)",
                       (record_class, selector, label, source, count))
    return class_counts, populated


def parse_dictionary(payload, path):
    # QueryBuilder renders these byte-oriented dictionaries by ASCII-folded key.
    lines = payload.decode("ascii").split("\n")
    available, total = map(int, lines[0].split("\t"))
    values = {}
    for line in filter(None, lines[1:]):
        value, raw_count = line.split("\t")
        count = int(raw_count)
        if (
            not value or len(value) > 200 or value != value.strip() or value in values
            or count <= 0 or any(not 32 <= ord(ch) <= 126 for ch in value)
        ):
            raise ValueError(f"invalid dictionary entry in {path}")
        values[value] = count
    if len(values) != available or not 0 < available <= total:
        raise ValueError(f"invalid dictionary counts for {path}")
    return available, total, values


def dictionaries(db, root, entries, aliases):
    prefixes = {cls: db for cls, db in CLASSES.values()}
    offered = {(cls, selector): f"{prefixes[cls]}-{source}"
               for (cls, source), selector in aliases.items()}
    counts = {}
    for (record_class, field), filename in offered.items():
        path = f"dictionaries/{filename}.dict"
        payload, digest = checked_ui_file(root, entries, path)
        available, total, values = parse_dictionary(payload, path)
        ordered = sorted(values, key=lambda value: (value.lower(), value))
        db.executemany("insert into dictionary values (?,?,?,?,?)", (
            (record_class, field, index, value, values[value])
            for index, value in enumerate(ordered)
        ))
        db.execute("insert into dictionary_catalog values (?,?,?,?,?)",
                   (record_class, field, available, total, digest))
        counts[filename] = {"available": available, "source_total": total, "sha256": digest}
    return counts


def apply_species_membership(db, root, release, expected_digest):
    manifest = json.loads((root / "species-filters.json").read_bytes())
    source = root / "species-filters.sqlite"
    digest = sha256(source)
    if digest != expected_digest:
        raise ValueError("QueryBuilder species filter checksum mismatch")
    expected = {"schema": "1", "scope": "full-release", "complete": "true", "release": release}
    if digest != manifest["sqlite_sha256"] or any(
        manifest.get(key) != value for key, value in expected.items()
    ):
        raise ValueError("incompatible QueryBuilder species filter source")
    db.execute("attach database ? as native_species",
               ((source.resolve().as_uri() + "?mode=ro&immutable=1"),))
    metadata = dict(db.execute("select key,value from native_species.metadata"))
    if any(metadata.get(key) != value for key, value in expected.items()):
        raise ValueError("incompatible QueryBuilder species filter metadata")
    for key, table in (("rows", "members"), ("species_count", "species")):
        count = db.execute(f"select count(*) from native_species.{table}").fetchone()[0]
        if count <= 0 or str(count) != metadata.get(key) or str(count) != manifest.get(key):
            raise ValueError("incomplete QueryBuilder species filter source")
    # The browser shows the same fixed list even when a release index is absent.
    offered = WEBSITE_SPECIES.read_text(encoding="ascii").splitlines()
    if "Dmel" not in offered or len(offered) != len(set(offered)) or not all(
        re.fullmatch(r"[A-Z][a-z]{3}", name) for name in offered
    ):
        raise ValueError("invalid QueryBuilder website species options")
    indexed = {name for name, in db.execute("select name from native_species.species")}
    db.executemany("insert into website_species values (?,?)",
                   [(name, name in indexed) for name in offered])
    # Website QueryBuilder filters FlyMart matches again for a specific species.
    # The legacy byte values "" and "0" mean absent. Keep every record for "all".
    db.execute("""
        update records set species_member=0 where species is not null and not exists (
            select 1 from native_species.members
            where species=records.species and id=cast(records.id as blob)
              and length(value)>0 and value<>x'30'
        )
    """)
    counts = dict(db.execute(
        "select data_class,sum(species_member) from records group by data_class"
    ))
    if not counts or any(
        count == 0 for name, count in counts.items() if name not in ("stock", "library", "construct")
    ):
        raise ValueError("incomplete QueryBuilder species membership")
    return digest, counts


def build(args):
    go_sources = (
        args.go_associations, args.go_associations_sha256,
        args.go_hierarchy, args.go_hierarchy_sha256,
    )
    if any(go_sources) and not all(go_sources):
        raise ValueError("provide both GO sources and their SHA-256 pins together")
    if not any(go_sources):
        go_sources = None
    if bool(args.gbrowse_exon_catalog) != bool(args.gbrowse_exon_catalog_sha256):
        raise ValueError("provide the GBrowse exon catalog and its manifest SHA-256 together")
    dump_digest = sha256(args.flymart_dump)
    if dump_digest != args.flymart_sha256:
        raise ValueError("FlyMart dump checksum mismatch")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output.parent) as scratch:
        path = Path(scratch) / "query-records.sqlite"
        db = sqlite3.connect(path, uri=True)
        try:
            db.executescript(SCHEMA.read_text(encoding="utf-8"))
            with db:
                entries = verified_ui(args.query_ui, args.release)
                metadata, aliases, known = field_layout(args, entries)
                class_counts, field_counts = records(db, args.flymart_dump, args.release, metadata)
                dictionary_counts = dictionaries(db, args.query_ui, entries, aliases)
                species_digest, species_counts = apply_species_membership(db, args.query_species, args.release, args.query_species_sha256)
                db.executemany("insert into known_fields values (?,?)", known)
                db.executemany("insert into metadata values (?,?)", {
                    "schema": "4",
                    "release": args.release,
                    "flymart_sha256": dump_digest,
                    "species_filter_sha256": species_digest,
                    **{f"{kind}_rows": str(count) for kind, count in class_counts.items()},
                }.items())
                go = build_go_catalog(db, *go_sources) if go_sources else None
                gbrowse = None
                if args.gbrowse_exon_catalog:
                    gbrowse = build_gbrowse_exons(
                        db, args.gbrowse_exon_catalog, args.gbrowse_exon_catalog_sha256, args.release
                    )
                    field_counts["gene"][EXON_FIELD] = gbrowse["dmel_gene_counts"]
            db.execute("detach database native_species")
            db.execute("analyze")
            if db.execute("pragma integrity_check").fetchone() != ("ok",):
                raise ValueError("invalid SQLite catalog")
        finally:
            db.close()
        digest = sha256(path)
        size = path.stat().st_size
        os.chmod(path, 0o444)
        os.replace(path, args.output)
    return {"release": args.release, "flymart_sha256": dump_digest, "record_counts": class_counts,
            "species_filter_sha256": species_digest, "species_member_counts": species_counts,
            "fields": field_counts, "dictionaries": dictionary_counts, "sqlite_bytes": size,
            "sqlite_sha256": digest, **({"go_catalog": go} if go else {}),
            **({"gbrowse_exon_catalog": gbrowse} if gbrowse else {})}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", required=True)
    parser.add_argument("--flymart-dump", required=True, type=Path)
    parser.add_argument("--flymart-sha256", required=True)
    parser.add_argument("--query-ui", required=True, type=Path)
    parser.add_argument("--query-fields", required=True, type=Path)
    parser.add_argument("--query-species", required=True, type=Path)
    parser.add_argument("--query-species-sha256", required=True)
    parser.add_argument("--go-associations", type=Path, help="release cvassobjects.cat")
    parser.add_argument("--go-associations-sha256")
    parser.add_argument("--go-hierarchy", type=Path, help="release go-basic.obo.gz")
    parser.add_argument("--go-hierarchy-sha256")
    parser.add_argument("--gbrowse-exon-catalog", type=Path, help="release GBrowse chromosome catalog directory")
    parser.add_argument("--gbrowse-exon-catalog-sha256", help="pinned SHA-256 of its query-gbrowse.json manifest")
    parser.add_argument("--output", required=True, type=Path)
    print(json.dumps(build(parser.parse_args()), indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
