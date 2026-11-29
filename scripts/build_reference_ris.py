#!/usr/bin/env python3
"""Build the releases' Citation Manager RIS records from an immutable FlyMart dump."""

import argparse
import gzip
import hashlib
import json
import os
import re
import sqlite3
import tempfile
import zlib
from contextlib import closing
from pathlib import Path

CREATE = re.compile(rb"CREATE TABLE `([^`]+)` \(")
COLUMN = re.compile(rb"\s+`([^`]+)` ")
INSERT = re.compile(rb"INSERT INTO `([^`]+)` VALUES ")
TOKEN = re.compile(rb"'(?:[^'\\]++|\\.)*+'|[^,()]+|[()]")
ESCAPE = re.compile(rb"\\(.)", re.S)
ESCAPES = dict(zip(b"0bnrtZ", (b"\x00", b"\x08", b"\n", b"\r", b"\t", b"\x1a")))
REFERENCE_ID = re.compile(r"FBrf[0-9]{7}\Z")
MAX_RECORD_BYTES = 2 * 1024 * 1024

RIS_TYPES = {
    "abstract": "ABST", "book": "BOOK", "conference report": "CONF", "film": "MCPT",
    "microscope slides": "ADVS", "news article": "NEWS", "paper": "JOUR", "review": "JOUR",
    "patent": "PAT", "personal communication to FlyBase": "PCOMM", "recording": "SOUND",
    "slides": "SLIDE", "thesis": "THES", "unpublished": "UNPB", "video": "VIDEO",
}
IDENTIFIERS = (("U2", "secondary_ids"), ("U3", "pubmed_id"), ("DO", "doi"))
CONTENT = (
    ("TI", "title"), ("PY", "year"), ("N1", "comments"),
    ("N1", "text_of_personal_communication"), ("AB", "conference_abstract"),
    ("AB", "pubmed_abstract"),
)
PUBLICATION = (
    ("T2", "parent_publication_title"), ("VL", "volume"), ("IS", "issue"),
    ("SN", "isbn"), ("UR", "url"), ("L2", "fulltext_url"),
)
PUBS = b"pubs__all__main"
AUTHORS = b"pubs__authors__dm"
FIELDS = {
    PUBS: {"fbid_key", "publication_type", "pages"}
    | {column for _, column in IDENTIFIERS + CONTENT + PUBLICATION},
    AUTHORS: {"fbid_key", "surname", "givennames", "fbrank"},
}
OPTIONAL_PUB_COLUMNS = {"conference_abstract", "fulltext_url"}


def tuple_values(line, start):
    fields = None
    for match in TOKEN.finditer(line, start):
        token = match[0]
        if token == b"(" and fields is None:
            fields = []
        elif token == b")" and fields is not None:
            yield fields
            fields = None
        elif fields is not None and token not in (b"(", b")"):
            fields.append(token)
        elif fields is not None or token.strip() != b";":
            raise ValueError("Unexpected FlyMart INSERT syntax")
    if fields is not None:
        raise ValueError("Incomplete FlyMart INSERT row")


def sql_text(token):
    if token == b"NULL":
        return ""
    if token.startswith(b"'"):
        token = ESCAPE.sub(lambda match: ESCAPES.get(match[1][0], match[1]), token[1:-1])
    return token.decode("utf-8")


def render_record(id_, publication, authors):
    kind = publication["publication_type"]
    fields = [("TY", RIS_TYPES.get(kind, "GEN")), ("U1", kind), ("ID", id_), ("U2", id_)]

    def add_fields(mapping):
        for tag, column in mapping:
            if (value := publication[column]) not in ("", "0"):
                fields.append((tag, value))

    add_fields(IDENTIFIERS)
    fields.extend(("AU", f"{surname}, {given}") for surname, given in authors)
    add_fields(CONTENT)
    if publication["pages"] not in ("", "0"):
        pages = re.split("-+", publication["pages"])
        fields.extend((tag, page) for tag, page in zip(("SP", "EP"), pages) if page not in ("", "0"))
    add_fields(PUBLICATION)
    fields.append(("ER", ""))
    return ("".join(f"{tag}  - {value}\n" for tag, value in fields) + "\n").encode()


def capture_tables(source, release, stage):
    layouts = {}
    columns = []
    creating = active = None
    completed = set()
    counts = dict.fromkeys(FIELDS, 0)
    verified_release = False
    with gzip.open(source, "rb") as dump:
        for line in dump:
            if line.startswith(b"-- Host:"):
                verified_release = line.rstrip().endswith(b"Database: " + release.encode())
                if not verified_release:
                    raise ValueError("FlyMart dump database does not match the requested release")
            if creating:
                if match := COLUMN.match(line):
                    columns.append(match[1].decode())
                elif line.startswith(b")"):
                    required = FIELDS[creating]
                    if creating == PUBS:
                        required = required - OPTIONAL_PUB_COLUMNS
                    if required - set(columns):
                        raise ValueError(f"Missing {creating.decode()} column(s): {required - set(columns)}")
                    positions = [(name, i) for i, name in enumerate(columns) if name in FIELDS[creating]]
                    layouts[creating] = (len(columns), positions)
                    creating = None
                continue
            if (match := CREATE.match(line)) and match[1] in FIELDS:
                creating = match[1]
                columns = []
                continue
            if line.startswith(b"UNLOCK TABLES;") and active:
                completed.add(active)
                active = None
                if completed == set(FIELDS):
                    break
                continue
            if not (match := INSERT.match(line)) or match[1] not in FIELDS:
                continue
            active = match[1]
            if active in completed:
                raise ValueError("Unexpected FlyMart table repeated in dump")
            width, positions = layouts[active]
            for values in tuple_values(line, match.end()):
                if len(values) != width:
                    raise ValueError(f"Unexpected column count in {active.decode()}")
                row = dict.fromkeys(FIELDS[active], "")
                row.update({name: sql_text(values[i]) for name, i in positions})
                id_ = row.pop("fbid_key")
                if not REFERENCE_ID.fullmatch(id_):
                    raise ValueError(f"Invalid reference key in {active.decode()}")
                if active == PUBS:
                    stage.execute(
                        "INSERT INTO publications VALUES (?,?)",
                        (id_, json.dumps(row, ensure_ascii=False, separators=(",", ":"))),
                    )
                else:
                    stage.execute(
                        "INSERT INTO authors VALUES (?,?,?,?)",
                        (id_, float(row["fbrank"]), row["surname"], row["givennames"]),
                    )
                counts[active] += 1
            stage.commit()
    if not verified_release or completed != set(FIELDS):
        raise ValueError("The FlyMart dump did not contain both complete reference tables")
    return counts


def snapshot_dump(source, snapshot, expected_sha256):
    digest = hashlib.sha256()
    with source.open("rb") as original, snapshot.open("wb") as verified:
        while chunk := original.read(1024 * 1024):
            verified.write(chunk)
            digest.update(chunk)
    if digest.hexdigest() != expected_sha256:
        raise ValueError("FlyMart dump SHA-256 does not match the release source")


def build(args):
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", args.release):
        raise ValueError("Use a FlyBase release such as FB2026_03")
    if args.output.exists():
        raise ValueError("The requested output file already exists")

    with tempfile.TemporaryDirectory(prefix=".reference-ris-", dir=args.output.parent) as temp:
        directory = Path(temp)
        temporary = directory / "reference-ris.sqlite"
        snapshot = directory / "flymart.sql.gz"
        snapshot_dump(args.dump, snapshot, args.dump_sha256)
        with closing(sqlite3.connect(directory / "source.sqlite")) as stage:
            stage.executescript("""
                CREATE TABLE publications(id TEXT PRIMARY KEY,row TEXT NOT NULL) WITHOUT ROWID;
                CREATE TABLE authors(id TEXT NOT NULL,rank REAL NOT NULL,surname TEXT NOT NULL,
                                     given TEXT NOT NULL,PRIMARY KEY(id,rank)) WITHOUT ROWID;
            """)
            counts = capture_tables(snapshot, args.release, stage)
            if counts != {PUBS: args.publications, AUTHORS: args.authors}:
                raise ValueError(f"Release source counts do not match the expected tables: {counts}")
            orphan = stage.execute("""
                SELECT authors.id FROM authors
                WHERE NOT EXISTS (SELECT 1 FROM publications WHERE publications.id = authors.id)
                LIMIT 1
            """).fetchone()
            if orphan:
                raise ValueError(f"Author row has no matching publication: {orphan[0]}")
            with closing(sqlite3.connect(temporary)) as db:
                db.executescript("""
                    CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
                    CREATE TABLE ris(id TEXT PRIMARY KEY,bytes INTEGER NOT NULL,body BLOB NOT NULL)
                        WITHOUT ROWID;
                """)
                for id_, row in stage.execute("SELECT id,row FROM publications ORDER BY id"):
                    authors = stage.execute(
                        "SELECT surname,given FROM authors WHERE id=? ORDER BY rank", (id_,)
                    )
                    record = render_record(id_, json.loads(row), authors)
                    if len(record) > MAX_RECORD_BYTES:
                        raise ValueError(f"The RIS record exceeds the raw record budget: {id_}")
                    db.execute("INSERT INTO ris VALUES (?,?,?)",
                               (id_, len(record), zlib.compress(record, level=6)))
                db.executemany("INSERT INTO metadata VALUES (?,?)", {
                    "schema": "1",
                    "release": args.release,
                    "complete": "true",
                    "scope": "full-release",
                    "dump_sha256": args.dump_sha256,
                    "records": str(counts[PUBS]),
                    "authors": str(counts[AUTHORS]),
                }.items())
                db.commit()
                if db.execute("PRAGMA quick_check").fetchone() != ("ok",):
                    raise ValueError("SQLite reference index integrity check failed")
        # A link publishes a finished file atomically without replacing an existing output.
        os.link(temporary, args.output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dump", required=True, type=Path, help="Release MySQL dump (.sql.gz)")
    parser.add_argument("--dump-sha256", required=True, help="Expected SHA-256 of the release dump")
    parser.add_argument("--release", required=True, help="FlyBase release, for example FB2026_03")
    parser.add_argument("--publications", required=True, type=int, help="Expected publication row count")
    parser.add_argument("--authors", required=True, type=int, help="Expected author row count")
    parser.add_argument("--output", required=True, type=Path, help="New SQLite output file")
    args = parser.parse_args()
    if args.publications <= 0 or args.authors <= 0:
        parser.error("Expected release row counts must be positive")
    build(args)
    with args.output.open("rb") as output:
        digest = hashlib.file_digest(output, "sha256").hexdigest()
    print(json.dumps({"release": args.release, "path": str(args.output),
                      "bytes": args.output.stat().st_size, "sha256": digest}))


if __name__ == "__main__":
    main()
