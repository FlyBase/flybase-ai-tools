#!/usr/bin/env python3
"""Build FlyBase Interaction Browser adjacency from its release source catalogs."""

import argparse
import hashlib
import json
import os
import re
import sqlite3
import subprocess
import tempfile
from collections import Counter
from contextlib import closing
from functools import lru_cache
from pathlib import Path

RECORD = re.compile(r"FB(?:gn|al)[0-9]{7}\Z")
CORPUS_ID = re.compile(r"FB[a-z]{2}[0-9]+\Z")
PARTNER = re.compile(r"FB(?:al|gn)[0-9]+")
SPLIT = re.compile(r"</fbsym>\s*[ ,|/]\s*<fbsym>")
TERM = re.compile(r"<cvterm>(?:[^=<>]+==\s*)?(\S[^<]*)<")
TRIM = {
    "enh+": re.compile(r"^.*phenotype\s+of\s+"),
    "sup+": re.compile(r"^.*phenotype\s+of\s+"),
    "enh-": re.compile(r"^.*enhanceable\s+"),
    "sup-": re.compile(r"^.*suppressible\s+"),
}
ALLOW = re.compile(r"FBgn[0-9]{7}(?:enh|sup)FBgn[0-9]{7}\Z")
SOURCE_READER = r"""
use strict;use warnings;use DB_File;use Fcntl qw(O_RDONLY);
tie my %rows, 'DB_File', $ARGV[0], O_RDONLY, 0, $DB_HASH or die $!;
print "$_\n" for sort keys %rows;
untie %rows;
"""


def snapshot(source, target, expected):
    digest = hashlib.sha256()
    with source.open("rb") as f, target.open("xb") as out:
        while chunk := f.read(1024 * 1024):
            out.write(chunk)
            digest.update(chunk)
    if digest.hexdigest() != expected:
        raise ValueError(f"The SHA-256 pin does not match {source.name}")


def require_standalone_symbols(source):
    for path in (source, source.resolve(strict=True)):
        for suffix in ("-journal", "-wal", "-shm"):
            sidecar = path.with_name(path.name + suffix)
            if sidecar.exists() or sidecar.is_symlink():
                raise ValueError("The symbol catalog has a SQLite sidecar")


def check_symbols(file, release):
    with file.open("rb") as source:
        header = source.read(20)
    if header[:16] != b"SQLite format 3\0" or header[18:20] != b"\x01\x01":
        raise ValueError("The symbol catalog must be a rollback-mode SQLite file")
    with closing(
        sqlite3.connect(file.as_uri() + "?mode=ro&immutable=1", uri=True)
    ) as db:
        values = dict(db.execute("SELECT key,value FROM metadata"))
        if (
            db.execute("SELECT 1 FROM maps WHERE source='symbols' LIMIT 1").fetchone()
            is None
        ):
            raise ValueError("The symbol catalog has no symbols partition")
    for key, expected in {
        "schema": "1",
        "scope": "full-release",
        "complete": "true",
        "release": release,
    }.items():
        if values.get(key) != expected:
            raise ValueError("Incompatible release metadata in the symbol catalog")


def associations(file):
    source = None
    source_prefix = None
    with file.open("rb") as rows:
        for raw in rows:
            if raw[:1].isspace():
                if source is None:
                    continue
                fields = raw.split(None, 1)
            else:
                source = None
                if not raw.startswith((b"FBgn", b"FBal")):
                    continue
                entry = raw.split(None, 2)
                source = entry[0].decode()
                if not RECORD.fullmatch(source):
                    raise ValueError("Malformed graph-associated source ID")
                source_prefix = source[:4]
                fields = entry[1:]
            if not fields:
                continue
            target = fields[0].split(b":", 1)[-1]
            other_prefix = b"FBal" if source_prefix == "FBgn" else b"FBgn"
            if target.startswith(other_prefix):
                resolved = target.decode()
                if not RECORD.fullmatch(resolved):
                    raise ValueError("Malformed graph-associated target ID")
                yield source, resolved


def insert_statements(db, file, symbols):
    @lru_cache(maxsize=None)
    def accepts(target):
        for key in (f"utf8 {target}", target):
            result = symbols.execute(
                "SELECT value FROM maps WHERE source='symbols' AND id=?", (key,)
            ).fetchone()
            if result is not None:
                symbol = result[0].split("\t", 1)[0]
                return "\\" not in symbol and "::" not in symbol
        return True

    count = 0
    with file.open(encoding="utf-8") as rows:
        for count, line in enumerate(rows, 1):
            id_, kind, raw = line.split("\t", 2)
            if not CORPUS_ID.fullmatch(id_) or kind not in (*TRIM, "ppi"):
                raise ValueError(f"Malformed interaction statement at row {count}")
            terms = Counter(TERM.findall(raw))
            prefix = "FBgn" if kind == "ppi" else "FBal"
            payload = TRIM[kind].sub("", raw) if kind in TRIM else raw
            for part in SPLIT.split(payload):
                neighbor = next(
                    (
                        value
                        for value in PARTNER.findall(part)
                        if value.startswith(prefix)
                    ),
                    "",
                )
                if neighbor:
                    if not RECORD.fullmatch(neighbor):
                        raise ValueError(
                            f"Malformed interaction partner at row {count}"
                        )
                    if accepts(neighbor):
                        db.execute(
                            "INSERT OR IGNORE INTO neighbors VALUES (?,?,?)",
                            (id_, kind, neighbor),
                        )
                        db.executemany(
                            "INSERT OR IGNORE INTO qualified_neighbors VALUES (?,?,?,?)",
                            ((id_, kind, label, neighbor) for label in terms),
                        )
            db.executemany(
                """
                INSERT INTO features VALUES (?,?,?,?)
                ON CONFLICT(id,kind,label) DO UPDATE SET count=count+excluded.count
            """,
                ((id_, kind, label, n) for label, n in terms.items()),
            )
    return count


def build(args):
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", args.release):
        raise ValueError("Supply a FlyBase FBYYYY_NN release")
    output = args.output.resolve()
    if output.exists():
        raise ValueError("The output file already exists")
    require_standalone_symbols(args.symbols)
    with tempfile.TemporaryDirectory(
        prefix=".interaction-", dir=output.parent
    ) as folder:
        dir_ = Path(folder)
        statements, allowed, relations, symbols, target = (
            dir_ / name
            for name in (
                "statements.cat",
                "allowed.bdb",
                "general.cat",
                "maps.sqlite",
                "network.sqlite",
            )
        )
        snapshot(args.statements, statements, args.statements_sha256)
        snapshot(args.allowed, allowed, args.allowed_sha256)
        snapshot(args.relationships, relations, args.relationships_sha256)
        snapshot(args.symbols, symbols, args.symbols_sha256)
        check_symbols(symbols, args.release)
        with (
            closing(sqlite3.connect(target)) as db,
            closing(
                sqlite3.connect(symbols.as_uri() + "?mode=ro&immutable=1", uri=True)
            ) as maps,
        ):
            if db.execute("PRAGMA journal_mode=DELETE").fetchone() != ("delete",):
                raise ValueError("The output database must use rollback journaling")
            db.executescript("""
                CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
                CREATE TABLE associations(id TEXT, target TEXT, PRIMARY KEY(id,target)) WITHOUT ROWID;
                CREATE TABLE neighbors(id TEXT, kind TEXT, neighbor TEXT,
                    PRIMARY KEY(id,kind,neighbor)) WITHOUT ROWID;
                CREATE TABLE qualified_neighbors(id TEXT, kind TEXT, label TEXT, neighbor TEXT,
                    PRIMARY KEY(id,kind,label,neighbor)) WITHOUT ROWID;
                CREATE TABLE features(id TEXT, kind TEXT, label TEXT, count INTEGER NOT NULL,
                    PRIMARY KEY(id,kind,label)) WITHOUT ROWID;
                CREATE TABLE allowed(pair TEXT PRIMARY KEY) WITHOUT ROWID;
            """)
            keys = subprocess.check_output(
                [
                    "perl",
                    "-MDB_File",
                    "-MFcntl=O_RDONLY",
                    "-e",
                    SOURCE_READER,
                    str(allowed),
                ],
                text=True,
            ).splitlines()
            if len(keys) != args.allowed_rows or any(
                not ALLOW.fullmatch(key) for key in keys
            ):
                raise ValueError("The full-release interaction allowlist is invalid")
            db.executemany("INSERT INTO allowed VALUES (?)", ((key,) for key in keys))
            db.executemany(
                "INSERT OR IGNORE INTO associations VALUES (?,?)",
                associations(relations),
            )
            if insert_statements(db, statements, maps) != args.statement_rows:
                raise ValueError(
                    "The source statement count does not match the release"
                )
            counts = {
                table: db.execute(f"SELECT count(*) FROM {table}").fetchone()[0]
                for table in ("associations", "neighbors", "qualified_neighbors", "features", "allowed")
            }
            for table, count in counts.items():
                if count == 0:
                    raise ValueError(
                        f"The full-release interaction table {table} is empty"
                    )
            db.executemany(
                "INSERT INTO metadata VALUES (?,?)",
                {
                    "schema": "2",
                    "scope": "full-release",
                    "complete": "true",
                    "release": args.release,
                    "counts": json.dumps(counts, sort_keys=True),
                    "sources": json.dumps(
                        {
                            name: getattr(args, f"{name}_sha256")
                            for name in (
                                "statements",
                                "allowed",
                                "relationships",
                                "symbols",
                            )
                        },
                        sort_keys=True,
                    ),
                }.items(),
            )
            db.commit()
            if db.execute("PRAGMA quick_check").fetchone() != ("ok",):
                raise ValueError("SQLite graph index integrity check failed")
        os.link(target, output)
    with output.open("rb") as result:
        digest = hashlib.file_digest(result, "sha256").hexdigest()
    return {
        "release": args.release,
        "bytes": output.stat().st_size,
        "sha256": digest,
        "counts": counts,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--release", required=True)
    p.add_argument("--output", type=Path, required=True)
    for name, source in {
        "statements": "interaction statements catalog (interactions.cat)",
        "allowed": "gene interaction allowlist (interactions_genes_filter.bdbhash)",
        "relationships": "general cross-reference catalog (relationship-sources/crossrefs.cat)",
        "symbols": "standalone release map database (maps.sqlite)",
    }.items():
        p.add_argument("--" + name, type=Path, required=True, help=source)
        p.add_argument(
            "--" + name + "-sha256", required=True, help=f"verified SHA-256 of {source}"
        )
    p.add_argument(
        "--statement-rows",
        type=int,
        required=True,
        help="expected number of interaction statements",
    )
    p.add_argument(
        "--allowed-rows",
        type=int,
        required=True,
        help="expected number of gene allowlist keys",
    )
    print(json.dumps(build(p.parse_args()), sort_keys=True))


if __name__ == "__main__":
    main()
