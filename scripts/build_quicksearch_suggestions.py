#!/usr/bin/env python3
"""Project the website's QuickSearch autocomplete dictionaries into a sealed SQLite file."""

import argparse
import gzip
import hashlib
import os
import shutil
import sqlite3
import sys
import tempfile
from contextlib import closing
from pathlib import Path

DICTIONARIES = (
    "cv-GO",
    "cv-biological_process",
    "cv-cellular_component",
    "cv-molecular_function",
    "fbgn-INTERPRO_DOMAINS",
    "fbgn-SYMBOL",
    "fbrf-AUTHORS",
    "fbrf-PARENT_PUBLICATION_ABBREVIATION",
    "fbrf-PUBLICATION_TYPE",
)
MAX_DICTIONARY_BYTES = 8 * 1024 * 1024
MAX_IMAGE_BYTES = 192 * 1024 * 1024
MAX_LOOKUP_KEY_BYTES = 15
MAX_OFFSET_BYTES = 1024 * 1024


def bounded_offsets(src, name, raw):
    rows = src.execute(
        """
        SELECT CASE WHEN typeof(key) = 'blob' AND length(key) BETWEEN 1 AND ? THEN key END,
               CASE WHEN typeof(value) = 'blob' AND length(value) BETWEEN 1 AND ? THEN value END
        FROM offsets WHERE dictionary = ? ORDER BY key
        """, (MAX_LOOKUP_KEY_BYTES, MAX_OFFSET_BYTES, name)
    )
    for key, value in rows:
        if key is None or value is None:
            raise ValueError(f"Invalid or oversized lookup offset in {name}")
        for field in value.split(b"\t"):
            if len(field) > 20 or not field.isdigit():
                raise ValueError(f"Malformed lookup offset in {name}")
            offset = int(field)
            if offset >= len(raw) or (offset != 0 and raw[offset - 1] != ord("\n")):
                raise ValueError(f"Lookup offset does not start a dictionary row in {name}")
        yield key, value


def build(source_path, release, output_path):
    configured_path = source_path
    source_path = configured_path.resolve(strict=True)
    with source_path.open("rb") as source_file:
        header = source_file.read(20)
    if header[:16] != b"SQLite format 3\0" or header[18:20] != b"\x01\x01":
        raise ValueError("The website dictionary source must be a sealed SQLite file")
    if any(os.path.lexists(str(path) + suffix) for path in {source_path, configured_path}
           for suffix in ("-wal", "-shm", "-journal")):
        raise ValueError("The website dictionary source has SQLite sidecars")
    source_uri = source_path.as_uri() + "?mode=ro&immutable=1"
    with (
        closing(sqlite3.connect(source_uri, uri=True)) as src,
        closing(sqlite3.connect(output_path)) as dst,
    ):
        expected = {
            "schema": "1",
            "scope": "full-release",
            "complete": "true",
            "lookup_key_bytes": "12",
            "release": release,
        }
        metadata = dict(src.execute("SELECT key, value FROM metadata"))
        for key, value in expected.items():
            if metadata.get(key) != value:
                raise ValueError(f"Source {key} does not match {value}")

        dst.executescript("""
            PRAGMA page_size = 4096;
            PRAGMA max_page_count = 49152;
            CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
            CREATE TABLE dictionaries (
                id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE,
                raw BLOB NOT NULL, offset_count INTEGER NOT NULL
            );
            CREATE TABLE offsets (
                dictionary_id INTEGER NOT NULL, key BLOB NOT NULL, value BLOB NOT NULL,
                PRIMARY KEY (dictionary_id, key)
            ) WITHOUT ROWID;
        """)
        offset_count = 0
        for dictionary_id, dictionary in enumerate(DICTIONARIES, start=1):
            name = f"indices/FBSQLdicts/{dictionary}.full.dict"
            row = src.execute(
                "SELECT CASE WHEN typeof(raw) = 'blob' AND length(raw) BETWEEN 1 AND ? THEN raw END, "
                "available, raw_sha256, entries "
                "FROM dictionaries WHERE name = ?", (MAX_DICTIONARY_BYTES, name)
            ).fetchone()
            if not row or not isinstance(row[0], bytes) or row[1] != 1:
                raise ValueError(f"Unavailable or oversized dictionary {name}")
            raw, _, raw_sha256, expected_count = row
            raw.decode("utf-8")
            if hashlib.sha256(raw).hexdigest() != raw_sha256:
                raise ValueError(f"Dictionary checksum does not match {name}")
            inserted = dst.executemany(
                "INSERT INTO offsets VALUES (?, ?, ?)",
                ((dictionary_id, key, value) for key, value in bounded_offsets(src, name, raw)),
            )
            copied = inserted.rowcount
            if copied <= 0 or copied != expected_count:
                raise ValueError(f"Incomplete dictionary {name}")
            dst.execute("INSERT INTO dictionaries VALUES (?, ?, ?, ?)", (dictionary_id, name, raw, copied))
            offset_count += copied

        metadata = {
            "schema": "1",
            "scope": "quicksearch-suggestions",
            "complete": "true",
            "lookup_key_bytes": expected["lookup_key_bytes"],
            "release": release,
            "dictionary_count": str(len(DICTIONARIES)),
            "offset_count": str(offset_count),
        }
        dst.executemany("INSERT INTO metadata VALUES (?, ?)", metadata.items())
        dst.commit()
        if dst.execute("PRAGMA quick_check").fetchone() != ("ok",):
            raise ValueError("Invalid output database")
    if output_path.stat().st_size > MAX_IMAGE_BYTES:
        raise ValueError("Suggestion index exceeds its size limit")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path, help="Immutable website dictionaries.sqlite")
    parser.add_argument("--release", required=True)
    output = parser.add_mutually_exclusive_group(required=True)
    output.add_argument("--output", type=Path)
    output.add_argument("--stdout-gzip", action="store_true", help="Stream a gzip-compressed image")
    args = parser.parse_args()

    scratch_parent = args.output.parent if args.output else None
    with tempfile.TemporaryDirectory(prefix="quicksearch-suggestions-", dir=scratch_parent) as scratch:
        image = Path(scratch) / "suggestions.sqlite"
        build(args.source, args.release, image)
        if args.stdout_gzip:
            with (
                image.open("rb") as src,
                gzip.GzipFile(fileobj=sys.stdout.buffer, mode="wb", compresslevel=5, mtime=0) as out,
            ):
                shutil.copyfileobj(src, out, 1024 * 1024)
        else:
            os.link(image, args.output)


if __name__ == "__main__":
    main()
