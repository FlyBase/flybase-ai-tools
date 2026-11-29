"""Build a release-matched index of the website's ordinary QueryBuilder dropdowns."""
import argparse
from collections import Counter
from contextlib import closing
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import re
import sqlite3
import tempfile

from build_query_field_catalog import field_catalog

DATA = Path(__file__).resolve().parents[1] / "mcp/data"
FIELD_CATALOG = DATA / "query_field_catalog.json"
SCHEMA = DATA / "query_field_values_schema.sql"
ORDINARY = re.compile(r"fb[a-z]{2}")
NUMBER_KIND = re.compile(r"(int|real|digital|cloc)$", re.IGNORECASE | re.ASCII)
FIELD = re.compile(r"[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}")
VALUE_SUFFIX = re.compile(rb"\s*;\s*(FB[a-z]{2}|GO|SO):?[0-9]+\s*$")
CYTOLOGICAL = {"CLOC", "CLX", "CYTOGENETIC_MAP"}


def popup_filename(dataset, entry):
    if not ORDINARY.fullmatch(dataset) or NUMBER_KIND.search(entry["type"] or ""):
        return None
    qualifier, name = entry["field"].split("-", 1)
    if qualifier != dataset or not FIELD.fullmatch(name):
        raise ValueError(f"invalid QueryBuilder popup field {entry['field']}")
    return f"{dataset}-{name.upper()}.dict"


def parse_popup(raw, name):
    header, *lines = raw.split(b"\n")
    match = re.fullmatch(rb"([0-9]+)\t([0-9]+)", header)
    if not match:
        raise ValueError(f"invalid QueryBuilder popup header for {name}")
    declared, total = map(int, match.groups())
    values = {}
    for line in lines:
        if not line:
            continue
        value, _, raw_count = line.partition(b"\t")
        if (
            not value or len(value) > 4_096 or any(byte < 32 or byte == 127 for byte in value)
            or not raw_count.isdigit() or int(raw_count) <= 0 or value in values
        ):
            raise ValueError(f"invalid QueryBuilder popup value for {name}")
        if b"cvterm>" in value or VALUE_SUFFIX.search(value):
            raise ValueError(f"QueryBuilder popup requires a display transformation for {name}")
        values[value] = int(raw_count)
    if not 0 < declared == len(values) <= total:
        raise ValueError(f"inconsistent QueryBuilder popup counts for {name}")
    # The website's popup sorts bytes by ASCII-folded value, with the original
    # bytes breaking ties. This preserves non-ASCII case and distinct choices.
    ordered = sorted(values, key=lambda value: (value.lower(), value))
    return total, [(value.decode("utf-8"), values[value]) for value in ordered]


def sources(root, override):
    manifest_path = root / "query-ui.json"
    raw_manifest = manifest_path.read_bytes()
    manifest = json.loads(raw_manifest)
    files = {row["file"]: row for row in manifest["files"]}
    if (
        manifest["schema"] != 1 or len(files) != len(manifest["files"])
        or sum(name.startswith("dictionaries/") for name in files) != manifest["dictionary_count"]
    ):
        raise ValueError("invalid QueryBuilder UI manifest")
    bundled = FIELD_CATALOG.read_bytes()
    catalog = field_catalog(root)
    if catalog != json.loads(bundled):
        raise ValueError("QueryBuilder UI fields differ from the bundled release catalog")
    dictionary_root = override or root / "dictionaries"
    counts = Counter()
    menus = []
    for dataset in catalog["datasets"]:
        code = dataset["dataset"]
        for entry in dataset["fields"]:
            if not ORDINARY.fullmatch(code):
                counts["specialized_editor"] += 1
                continue
            name = popup_filename(code, entry)
            if name is None:
                counts["numeric_or_cytological_editor"] += 1
                continue
            record = files.get(f"dictionaries/{name}")
            if record is None:
                counts["no_popup"] += 1
                continue
            if name.split("-", 1)[1].removesuffix(".dict") in CYTOLOGICAL:
                raise ValueError(f"QueryBuilder popup requires cytological display rules for {name}")
            raw = (dictionary_root / name).read_bytes()
            digest = sha256(raw).hexdigest()
            if len(raw) != record["bytes"] or digest != record["sha256"]:
                raise ValueError(f"QueryBuilder popup does not match the release manifest: {name}")
            total, choices = parse_popup(raw, name)
            counts["popup"] += 1
            menus.append((code, entry["field"], total, digest, choices))
    if not menus:
        raise ValueError("empty QueryBuilder popup catalog")
    return catalog["release"], sha256(bundled).hexdigest(), sha256(raw_manifest).hexdigest(), counts, menus


def build(root, dictionaries, output):
    release, fields_digest, ui_digest, disposition, menus = sources(root, dictionaries)
    if output.exists():
        raise ValueError("QueryBuilder popup index already exists")
    with tempfile.TemporaryDirectory(dir=output.parent) as work:
        path = Path(work) / "popups.sqlite"
        with closing(sqlite3.connect(path)) as db, db:
            db.execute("PRAGMA page_size=4096")
            if db.execute("PRAGMA journal_mode=DELETE").fetchone() != ("delete",):
                raise ValueError("QueryBuilder popup index requires rollback journal mode")
            db.execute("PRAGMA foreign_keys=ON")
            db.executescript(SCHEMA.read_text())
            counts = {}
            for code, field, total, digest, choices in sorted(menus):
                db.execute("INSERT INTO menus VALUES (?,?,?,?,?)", (code, field, len(choices), total, digest))
                db.executemany("INSERT INTO choices VALUES (?,?,?,?,?)", (
                    (code, field, ordinal, value, count)
                    for ordinal, (value,count) in enumerate(choices)
                ))
                counts[field] = {"choices": len(choices),"source_total": total,"source_sha256": digest}
            values = sum(row["choices"] for row in counts.values())
            metadata = {
                "schema": "1", "scope": "website-querybuilder-popups", "release": release,
                "field_catalog_sha256": fields_digest, "query_ui_sha256": ui_digest,
                "menu_count": str(len(counts)), "choice_count": str(values), "complete": "true",
            }
            db.executemany("INSERT INTO metadata VALUES (?,?)", sorted(metadata.items()))
            if db.execute("PRAGMA quick_check").fetchone() != ("ok",):
                raise ValueError("QueryBuilder popup SQLite integrity check failed")
        path.chmod(0o444)
        with path.open("rb") as stream:
            digest = file_digest(stream, "sha256").hexdigest()
        size = path.stat().st_size
        os.link(path, output)
    return {
        **metadata, "source_field_status": disposition, "menus": counts,
        "sqlite_sha256": digest, "sqlite_bytes": size,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--query-ui", required=True, type=Path, help="release query-ui directory with manifest and fields")
    parser.add_argument("--dictionaries", type=Path, help="optional alternative directory for the exact dictionary bytes")
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    print(json.dumps(build(args.query_ui,args.dictionaries,args.output), indent=2, sort_keys=True))
