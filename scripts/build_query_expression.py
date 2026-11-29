#!/usr/bin/env python3
"""Build the release-native expression statement query sidecar from sealed sources."""
import argparse
from contextlib import closing
from hashlib import file_digest
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile

SCHEMA = Path(__file__).resolve().parents[1] / "mcp/data/query_expression_schema.sql"
ID = re.compile(rb"(FB(?:gn|ti|tp))[0-9]{7,10}")
ALLELE = re.compile(rb"FBal[0-9]{7,10}")
TERM = re.compile(rb"([1-7]) ([A-Za-z]+:[0-9]+)?")
TERM_NAMESPACES = (
    (b"FBdv", b"FBbt", b"GO"),
    (b"FBcv",),
    (b"FBbt",),
    (b"FBcv", b"MI"),
    (b"GO", b"FBbt", b"SO"),
    (b"FBcv", b"MI"),
    (b"MI", b"FBcv"),
)
TERM_WIDTHS = {b"FBbt": 8, b"FBdv": 8, b"FBcv": 7, b"GO": 7, b"SO": 7, b"MI": 4}
FIRST_ASSOCIATION = re.compile(rb"(\w+)[ \t]+(FB[a-z]{2}[0-9]+)")
NEXT_ASSOCIATION = re.compile(rb"[ \t]+(FB[a-z]{2}[0-9]+)")
CLASS = {"FBgn": "gene", "FBti": "insertion", "FBtp": "construct", "FBal": "allele"}
BERKELEY_OFFSETS = r"""
use strict; use DB_File; use Fcntl qw(O_RDONLY);
tie my %index,'DB_File',$ARGV[0],O_RDONLY,0,$DB_HASH or die "open offset index: $!";
if ($ARGV[1] eq 'selected') {
    while (<STDIN>) {
        chomp;
        print unpack('H*',$_),"\t",$index{$_},"\n" if exists $index{$_};
    }
} else {
    while (my ($key,$offset) = each %index) {
        print unpack('H*',$key),"\t",$offset,"\n";
    }
}
untie %index;
"""


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def sealed_species_path(source):
    path = source.resolve(strict=True)
    for candidate in {source, path}:
        if any(os.path.lexists(str(candidate) + suffix) for suffix in ("-journal", "-wal", "-shm")):
            raise ValueError("expression species source has a SQLite sidecar")
    with path.open("rb") as stream:
        header = stream.read(20)
    if header[:16] != b"SQLite format 3\x00" or header[18:20] != b"\x01\x01":
        raise ValueError("expression species source must be a sealed rollback-mode SQLite file")
    return path


def verified_sources(args):
    root = args.crossrefs
    paths = {
        "neighbors": root / "gobo/expression_neighbors_hr.cat",
        "hits": root / "gobo/expression_hits.cat",
        "offsets": root / "gobo/expression_hits.cat.bdbhash",
        "association_catalog": root / "crossrefs.cat",
        "association_offsets": root / "crossrefs.bdbhash",
        "species": sealed_species_path(args.species),
    }
    expected = json.loads(args.source_checksums.read_text())
    if expected["release"] != args.release or set(expected["files"]) != paths.keys():
        raise ValueError("incompatible expression source receipt")
    for role, path in paths.items():
        if expected["files"][role] != {"bytes": path.stat().st_size, "sha256": digest(path)}:
            raise ValueError(f"expression source checksum mismatch for {role}")
    return paths, expected["files"]


def offset_index(path, keys=None):
    selected = keys is not None
    export = subprocess.run(
        ["perl", "-e", BERKELEY_OFFSETS, "--", str(path), "selected" if selected else "all"],
        input=b"".join(key + b"\n" for key in sorted(keys)) if selected else b"",
        capture_output=True, check=True, timeout=60,
    )
    offsets = {}
    for line in export.stdout.splitlines():
        encoded, raw = line.split(b"\t")
        key = bytes.fromhex(encoded.decode("ascii"))
        match = re.fullmatch(rb"([0-9]{1,15})(?:-[0-9]{1,15})?" if selected else rb"([0-9]{1,15})", raw)
        if not match or key in offsets:
            raise ValueError("invalid or duplicate native offset")
        offsets[key] = int(match[1])
    return offsets


def hit_groups(path):
    offset = 0
    header = None
    with path.open("rb") as source:
        for line in source:
            if not line.endswith(b"\n"):
                raise ValueError("unterminated expression hit line")
            if line.startswith(b"| "):
                if header is not None:
                    yield start, header, ids
                start, header, ids = offset, line[:-1], set()
            elif header is not None and line.startswith((b" ", b"\t")):
                for id_ in line.split():
                    if not ID.fullmatch(id_):
                        raise ValueError(f"unsupported expression hit ID {id_!r}")
                    ids.add(id_)
            else:
                raise ValueError("invalid expression hit block")
            offset += len(line)
    if header is not None:
        yield start, header, ids


def terms(header):
    if not header.startswith(b"| ") or not header.endswith(b" |"):
        raise ValueError("malformed expression statement boundary")
    for token in header[2:-2].split(b" | "):
        match = TERM.fullmatch(token)
        if match is None:
            raise ValueError(f"unrecognized native expression token {token!r}")
        if match[2]:
            position = int(match[1])
            namespace, digits = match[2].split(b":")
            if namespace not in TERM_NAMESPACES[position - 1] or len(digits) != TERM_WIDTHS[namespace]:
                raise ValueError(f"unsupported expression term at position {position}: {match[2]!r}")
            yield position, match[2].decode("ascii")


def associations(paths, raw_ids):
    offsets = offset_index(paths["association_offsets"], raw_ids)
    matches = {}
    with paths["association_catalog"].open("rb") as source:
        size = paths["association_catalog"].stat().st_size
        for id_, offset in offsets.items():
            if offset >= size:
                raise ValueError("association offset outside expression source")
            source.seek(offset)
            first = FIRST_ASSOCIATION.match(source.readline())
            if first is None or first[1] != id_:
                raise ValueError(f"association offset disagrees with the catalog for {id_!r}")
            result = {first[2]} if ALLELE.fullmatch(first[2]) else set()
            # The website's indexed block also stops at the first nonmatching line.
            while match := NEXT_ASSOCIATION.match(source.readline()):
                if ALLELE.fullmatch(match[1]):
                    result.add(match[1])
            matches[id_] = result
    return matches


def insert_statements(db, paths):
    native_offsets = offset_index(paths["offsets"])
    neighbors = set()
    with paths["neighbors"].open("rb") as source:
        for line in source:
            if not line.endswith(b"\n") or line[:-1] in neighbors:
                raise ValueError("duplicate or unterminated expression neighbor statement")
            neighbors.add(line[:-1])
    if not native_offsets or not native_offsets.keys() <= neighbors:
        raise ValueError("incomplete expression statement index")
    seen = set()
    origins = set()
    for offset, key, ids in hit_groups(paths["hits"]):
        if key in seen or key not in neighbors:
            raise ValueError("duplicate or unrecognized expression statement")
        seen.add(key)
        if key in native_offsets:
            if offset != native_offsets[key]:
                raise ValueError("expression offset disagrees with the hit catalog")
            origins.update(id_ for id_ in ids if id_[:4] in (b"FBti", b"FBtp"))
    if seen != neighbors:
        raise ValueError("expression hit and neighbor catalogs differ")
    expanded = associations(paths, origins)
    for ordinal, (_, key, ids) in enumerate(
        (group for group in hit_groups(paths["hits"]) if group[1] in native_offsets), 1
    ):
        tokens = sorted(set(terms(key)))
        if not tokens:
            raise ValueError(f"indexed expression statement {ordinal} contains no terms")
        for id_ in tuple(ids):
            ids.update(expanded.get(id_, ()))
        db.executemany("INSERT INTO terms VALUES (?,?,?)", ((pos, term, ordinal) for pos, term in tokens))
        db.executemany("INSERT INTO hits VALUES (?,?)", ((ordinal, id_.decode("ascii")) for id_ in sorted(ids)))
    counts = {kind: 0 for kind in CLASS.values()}
    for id_, in db.execute("SELECT DISTINCT id FROM hits ORDER BY id"):
        kind = CLASS[id_[:4]]
        db.execute("INSERT INTO record_ids VALUES (?,?)", (id_, kind))
        counts[kind] += 1
    if not all(counts.values()):
        raise ValueError("incomplete expression record classes")
    return len(native_offsets), counts, expanded


def attach_species(db, source, release):
    db.execute("ATTACH DATABASE ? AS native", (source.as_uri() + "?mode=ro&immutable=1",))
    metadata = dict(db.execute("SELECT * FROM native.metadata"))
    required = {"release": release, "schema": "1", "scope": "full-release", "complete": "true"}
    if any(metadata.get(key) != value for key, value in required.items()):
        raise ValueError("incompatible expression species source")


def build(args):
    paths, checksums = verified_sources(args)
    if args.output.exists():
        raise ValueError("expression output already exists")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output.parent) as directory:
        filename = Path(directory) / "expression.sqlite"
        with closing(sqlite3.connect(filename, uri=True)) as db, db:
            db.execute("PRAGMA page_size=4096")
            if db.execute("PRAGMA journal_mode=DELETE").fetchone() != ("delete",):
                raise ValueError("expression output requires a rollback-mode SQLite database")
            db.executescript(SCHEMA.read_text())
            attach_species(db, paths["species"], args.release)
            statement_count, class_counts, edges = insert_statements(db, paths)
            db.execute("""
                INSERT INTO membership
                SELECT n.species,r.id FROM native.members n CROSS JOIN record_ids r ON r.id=cast(n.id AS TEXT)
                WHERE length(n.value)>0 AND n.value<>x'30' AND r.data_class<>'construct'
                ORDER BY n.species,r.id
            """)
            counts = {name: db.execute(f"SELECT count(*) FROM {name}").fetchone()[0]
                      for name in ("terms", "hits", "record_ids", "membership")}
            metadata = {"schema": "1", "release": args.release, "complete": "true",
                "statement_count": str(statement_count), "species_filter_sha256": checksums["species"]["sha256"],
                **{f"{name}_rows": str(count) for name, count in counts.items()}}
            db.executemany("INSERT INTO metadata VALUES (?,?)", sorted(metadata.items()))
            db.commit()
            db.execute("DETACH DATABASE native")
            if db.execute("PRAGMA quick_check").fetchone() != ("ok",):
                raise ValueError("expression SQLite integrity check failed")
        filename.chmod(0o444)
        result = {"release": args.release, "source_files": checksums, "statement_count": statement_count,
            "class_counts": class_counts, "tables": counts, "associated_alleles": sum(map(len, edges.values())),
            "sqlite_bytes": filename.stat().st_size, "sqlite_sha256": digest(filename)}
        os.link(filename, args.output)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", required=True)
    parser.add_argument("--crossrefs", type=Path, required=True)
    parser.add_argument("--species", type=Path, required=True)
    parser.add_argument("--source-checksums", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    print(json.dumps(build(parser.parse_args()), indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
