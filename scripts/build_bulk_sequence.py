#!/usr/bin/env python3
"""Index the Dmel FASTA records used by FlyBase's Sequence Downloader."""

import argparse
from contextlib import closing
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile
import zlib


KINDS = ("FBgn", "FBtr", "FBpp")
BLOCK_SIZE = 64 * 1024
CHROMOSOMES = "data/fasta/dmel/dmel-all-chromosome.fasta.gz"
SCHEMA = """
CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE records (
    id TEXT PRIMARY KEY, bytes INTEGER NOT NULL, fasta BLOB NOT NULL
);
CREATE TABLE chromosomes (
    name TEXT PRIMARY KEY, length INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE genome (
    name TEXT NOT NULL, block INTEGER NOT NULL, residues BLOB NOT NULL,
    PRIMARY KEY (name, block)
);
"""


def verify(path, info):
    if path.stat().st_size != info["bytes"]:
        raise ValueError(f"incorrect source size: {path}")
    with path.open("rb") as source:
        if hashlib.file_digest(source, "sha256").hexdigest() != info["sha256"]:
            raise ValueError(f"incorrect source digest: {path}")


def fasta_records(source):
    header = None
    seq = bytearray()
    for raw in source:
        line = raw.rstrip(b"\r\n")
        if line.startswith(b">"):
            if header is not None:
                yield header, seq
            header, seq = line[1:], bytearray()
        elif not line:
            continue
        elif header is None or not re.fullmatch(rb"[a-zA-Z*\-]+", line):
            raise ValueError("invalid FASTA sequence line")
        else:
            seq.extend(line)
    if header is not None:
        yield header, seq


def record_id(header):
    fields = re.split(rb"\s", header, maxsplit=1)
    name = fields[0].rsplit(b"|", 1)[-1] if fields[0].startswith(b"gnl|") else fields[0]
    return name, fields[1] if len(fields) > 1 else b""


def fasta_bytes(name, description, residues):
    lines = [b">" + name + b" " + description]
    lines.extend(residues[i:i + 60] for i in range(0, len(residues), 60))
    return b"\n".join(lines) + b"\n"


def assert_release(metadata, release, schema, complete):
    expected = {"release": release, "schema": schema, "scope": "full-release", "complete": complete}
    if any(metadata.get(key) != value for key, value in expected.items()):
        raise ValueError(f"incompatible sequence source metadata for {release}")


def validate_catalog(path, info):
    verify(path, info)
    with path.open("rb") as source:
        for line in source:
            key, value = line.rstrip(b"\r\n").split(b"\t")
            if key != value:
                raise ValueError(f"non-identity accession mapping in {path}")


def index_ids(db, root, manifest, catalogs):
    counts = {}
    for kind in KINDS:
        base = f"indices/blast/dmel/{kind}"
        if base not in manifest["dbs"][kind]:
            raise ValueError(f"missing Dmel database for {kind}")
        files = {name: info for name, info in manifest["sources"].items()
                 if name.startswith(base + ".")}
        if not files:
            raise ValueError(f"missing manifest entries for {base}")
        # Reject unpinned files the extractor might otherwise consume beside the database.
        if {str(path.relative_to(root)) for path in root.glob(base + ".*")} != set(files):
            raise ValueError(f"unexpected database files for {base}")
        for name, info in files.items():
            verify(root / name, info)
        # The website falls back to the submitted ID when the catalog has no mapping.
        # Keep every accession in the pinned BLAST database.
        validate_catalog(root / f"indices/fasta/{kind}.cat", catalogs[kind])
        database = str(root / base)
        command = ["blastdbcmd", "-db", database, "-dbtype", "guess"]
        info = subprocess.check_output(command + ["-info"], text=True)
        match = re.search(r"([\d,]+) sequences;", info)
        expected = int(match[1].replace(",", "")) if match else 0
        if not expected:
            raise ValueError(f"unable to read sequence count for {kind}")
        counts[kind] = 0
        with subprocess.Popen(command + ["-entry", "all"], stdout=subprocess.PIPE) as source:
            try:
                for header, residues in fasta_records(source.stdout):
                    name, desc = record_id(header)
                    if not re.fullmatch(kind.encode() + rb"[0-9]{7}", name) or not residues:
                        raise ValueError(f"unexpected {kind} accession or empty sequence: {name!r}")
                    payload = fasta_bytes(name, desc, residues)
                    payload.decode("utf-8")
                    db.execute("INSERT INTO records VALUES (?, ?, ?)",
                               (name.decode("ascii"), len(payload), zlib.compress(payload)))
                    counts[kind] += 1
            except BaseException:
                source.kill()
                raise
            if source.wait() != 0 or counts[kind] != expected:
                raise ValueError(f"failed to extract complete {kind} database")
    return counts


def index_genome(db, root, manifest):
    verify(root / CHROMOSOMES, manifest["sources"][CHROMOSOMES])
    with gzip.open(root / CHROMOSOMES, "rb") as source:
        for header, residues in fasta_records(source):
            name = header.split()[0].decode("ascii")
            if not re.fullmatch(r"[a-zA-Z0-9_]+", name) or not residues:
                raise ValueError(f"invalid chromosome record: {name!r}")
            db.execute("INSERT INTO chromosomes VALUES (?, ?)", (name, len(residues)))
            db.executemany("INSERT INTO genome VALUES (?, ?, ?)", (
                (name, block // BLOCK_SIZE, zlib.compress(residues[block:block + BLOCK_SIZE]))
                for block in range(0, len(residues), BLOCK_SIZE)
            ))
    if db.execute("SELECT count(*) FROM chromosomes").fetchone()[0] == 0:
        raise ValueError("no chromosomes indexed")


def build(root, manifest_path, catalog_metadata_path, output, release):
    if output.exists():
        raise FileExistsError(output)
    raw_manifest = manifest_path.read_bytes()
    manifest = json.loads(raw_manifest)
    raw_catalog_metadata = catalog_metadata_path.read_bytes()
    catalog_metadata = json.loads(raw_catalog_metadata)
    assert_release(manifest, release, 1, True)
    assert_release(catalog_metadata, release, "1", "true")
    with tempfile.NamedTemporaryFile(dir=output.parent, prefix=".bulk-sequence-", delete=False) as f:
        temporary = Path(f.name)
    try:
        with closing(sqlite3.connect(temporary)) as db, db:
            db.executescript(SCHEMA)
            counts = index_ids(db, root, manifest, json.loads(catalog_metadata["sources"]))
            index_genome(db, root, manifest)
            db.executemany("INSERT INTO metadata VALUES (?, ?)", {
                "release": release,
                "schema": "1",
                "complete": "true",
                "sequence-manifest-sha256": hashlib.sha256(raw_manifest).hexdigest(),
                "sequence-catalog-metadata-sha256": hashlib.sha256(raw_catalog_metadata).hexdigest(),
                "counts": json.dumps(counts, sort_keys=True),
            }.items())
            if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
                raise ValueError("SQLite integrity check failed")
        os.chmod(temporary, 0o444)
        os.link(temporary, output)
        print(f"{output}: {counts}")
    finally:
        temporary.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", required=True, type=Path, help="release sequence data root")
    parser.add_argument("--manifest", required=True, type=Path, help="native sequence-manifest.json")
    parser.add_argument("--catalog-metadata", required=True, type=Path,
                        help="JSON object containing the native sequence-offsets.sqlite metadata table")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--release", required=True)
    args = parser.parse_args()
    build(args.root.resolve(), args.manifest, args.catalog_metadata, args.output, args.release)


if __name__ == "__main__":
    main()
