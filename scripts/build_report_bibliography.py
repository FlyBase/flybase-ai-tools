#!/usr/bin/env python3
"""Build a pageable citation index from release-matched FlyBase report archives."""
import argparse
from collections import Counter
import hashlib
from html import unescape
import json
import os
from pathlib import Path
import re
import sqlite3
import stat
import tempfile
from zipfile import ZipFile

BASE_ARCHIVES = {"FBba", "FBgn", "FBlc", "FBpp", "FBtr"}
EXTRA_ARCHIVES = {"FBab", "FBal", "FBch", "FBcl", "FBco", "FBgg", "FBhh", "FBsf", "FBsn",
                  "FBtc", "FBte", "FBti", "FBto", "FBtp"}
MAX_MEMBER_BYTES = 64 * 1024 * 1024
MAX_ROW_BYTES = 240 * 1024
OWNER = re.compile(rb'FlyBase ID\s*</div>\s*<div class="[^"]*">([^<]*)</div>')
MOUNT = re.compile(rb'<div\s+id="pubs_json"\s+data-pubs="([^"]*)"\s+data-pub-types="([^"]*)"\s*/?>')
SCHEMA = """
CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE bundles(id INTEGER PRIMARY KEY, digest BLOB NOT NULL UNIQUE, groups_json TEXT NOT NULL);
CREATE TABLE owners(owner TEXT PRIMARY KEY, bundle INTEGER NOT NULL REFERENCES bundles(id)) WITHOUT ROWID;
CREATE TABLE citations(id INTEGER PRIMARY KEY, row_json TEXT NOT NULL UNIQUE);
CREATE TABLE members(bundle INTEGER NOT NULL REFERENCES bundles(id), group_name TEXT NOT NULL,
                     ordinal INTEGER NOT NULL, citation INTEGER NOT NULL REFERENCES citations(id),
                     PRIMARY KEY(bundle,group_name,ordinal)) WITHOUT ROWID;
"""


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def write_bundle(db, digest, pubs, categories):
    if not isinstance(pubs, list) or not isinstance(categories, list):
        raise ValueError("expected a list of publications and a list of categories")
    counts = Counter()
    ids = set()
    representative = set()
    for row in pubs:
        if (not isinstance(row, dict) or set(row) != {"id", "year", "type", "miniref", "title"}
                or not isinstance(row["id"], str) or not re.fullmatch(r"FBrf[0-9]{7}", row["id"])
                or type(row["year"]) is not int or row["type"] == "all"
                or not all(isinstance(row[k], str) for k in ("type", "miniref", "title"))):
            raise ValueError("invalid publication record")
        seen = representative if row["type"] == "representative" else ids
        if row["id"] in seen:
            raise ValueError("duplicate publication within a bibliography role")
        seen.add(row["id"])
        counts[row["type"]] += 1
    if not representative.issubset(ids):
        raise ValueError("representative publication absent from the full bibliography")
    expected = dict(counts, all=len(ids))
    groups = []
    for group in categories:
        if (not isinstance(group, dict) or set(group) != {"name", "displayName", "count"}
                or not isinstance(group["name"], str) or not isinstance(group["displayName"], str)
                or type(group["count"]) is not int or expected.pop(group["name"], None) != group["count"]):
            raise ValueError("invalid publication category or count")
        groups.append({"name": group["name"], "label": group["displayName"], "count": group["count"]})
    group_json = encode(groups)
    if expected or len(group_json.encode()) > 8192:
        raise ValueError("incomplete or oversized bibliography category list")
    bundle = db.execute("INSERT INTO bundles(digest,groups_json) VALUES (?,?)", (digest, group_json)).lastrowid
    ordinals = Counter()
    for pub in pubs:
        row = encode({"id": pub["id"], "type": pub["type"], "year": pub["year"],
                      "title": pub["title"], "miniref": pub["miniref"]})
        if len(row.encode()) > MAX_ROW_BYTES:
            raise ValueError("publication row exceeds the supported response size")
        db.execute("INSERT INTO citations(row_json) VALUES (?) ON CONFLICT(row_json) DO NOTHING", (row,))
        citation, = db.execute("SELECT id FROM citations WHERE row_json=?", (row,)).fetchone()
        for name in (("representative",) if pub["type"] == "representative" else ("all", pub["type"])):
            db.execute("INSERT INTO members VALUES (?,?,?,?)", (bundle, name, ordinals[name], citation))
            ordinals[name] += 1
    return bundle


def read_report(db, owner, raw):
    identity = OWNER.search(raw)
    if not identity or identity[1].strip() != owner.encode():
        raise ValueError(f"{owner}: native report identity does not match its filename")
    blocks = MOUNT.finditer(raw)
    block = next(blocks, None)
    if block is None or next(blocks, None) is not None:
        raise ValueError(f"{owner}: missing or duplicate publication data")
    digest = hashlib.sha256(block[0]).digest()
    found = db.execute("SELECT id FROM bundles WHERE digest=?", (digest,)).fetchone()
    if found is None:
        try:
            pubs, categories = (json.loads(unescape(attr.decode("utf-8"))) for attr in block.groups())
            bundle = write_bundle(db, digest, pubs, categories)
        except (ValueError, TypeError, KeyError) as error:
            raise ValueError(f"{owner}: {error}") from error
    else:
        bundle, = found
    db.execute("INSERT INTO owners VALUES (?,?)", (owner, bundle))


def file_identity(fd):
    st = os.fstat(fd)
    if not stat.S_ISREG(st.st_mode):
        raise ValueError("expected a regular archive file")
    return st.st_dev, st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns


def add_archive(db, path, prefix, spec):
    if not re.fullmatch(r"[0-9a-f]{64}", spec["sha256"]) or type(spec["reports"]) is not int or spec["reports"] < 1:
        raise ValueError(f"invalid archive specification for {prefix}")
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NONBLOCK), "rb") as stream:
        before = file_identity(stream.fileno())
        if hashlib.file_digest(stream, "sha256").hexdigest() != spec["sha256"]:
            raise ValueError(f"{path}: archive digest differs from the trusted release manifest")
        with ZipFile(stream) as archive:
            members = archive.infolist()
            if len(members) != spec["reports"]:
                raise ValueError(f"{path}: archive report count differs from manifest")
            # Constructs, plasmids and molecular segments share a release archive.
            if prefix == "FBtp":
                owner_pattern = r"((?:FBtp|FBmc|FBms)[0-9]{7})"
            elif prefix == "FBsf":
                owner_pattern = r"(FBsf[0-9]{10})"
            else:
                owner_pattern = rf"({prefix}[0-9]{{7}})"
            filename = re.compile(owner_pattern + r"\.tx")
            for member in members:
                match = filename.fullmatch(member.filename)
                if not match or member.file_size > MAX_MEMBER_BYTES:
                    raise ValueError(f"unexpected archive member {member.filename}")
                with archive.open(member) as entry:
                    raw = entry.read(MAX_MEMBER_BYTES + 1)
                if len(raw) != member.file_size or len(raw) > MAX_MEMBER_BYTES:
                    raise ValueError(f"invalid length for {member.filename}")
                read_report(db, match[1], raw)
        if before != file_identity(stream.fileno()):
            raise ValueError(f"source archive changed during index build: {path}")


def build(directory, manifest, release, output):
    spec = json.loads(manifest.read_bytes())
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release) or spec["release"] != release:
        raise ValueError("source manifest release mismatch")
    supplied = set(spec["archives"])
    if not BASE_ARCHIVES <= supplied <= BASE_ARCHIVES | EXTRA_ARCHIVES:
        raise ValueError("source manifest must include the five base archives and only supported extra archives")
    if os.path.lexists(output):
        raise FileExistsError(output)
    fd, tmp = tempfile.mkstemp(dir=output.parent, prefix=".bibliography-")
    os.close(fd)
    try:
        db = sqlite3.connect(tmp)
        try:
            db.execute("PRAGMA foreign_keys=ON")
            db.executescript(SCHEMA)
            with db:
                for prefix in sorted(supplied):
                    add_archive(db, directory / f"{prefix}.zip", prefix, spec["archives"][prefix])
                db.executemany("INSERT INTO metadata VALUES (?,?)", [
                    ("release", release), ("schema_version", "1"), ("complete", "true"),
                    ("sources", encode(spec["archives"])),
                ])
            if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)] or db.execute("PRAGMA foreign_key_check").fetchone():
                raise ValueError("bibliography index failed integrity verification")
        finally:
            db.close()
        os.chmod(tmp, 0o444)
        os.link(tmp, output)
    finally:
        os.unlink(tmp)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--directory", required=True, type=Path, help="directory of released report ZIP archives")
    parser.add_argument("--source-manifest", required=True, type=Path)
    parser.add_argument("--release", required=True)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    build(args.directory, args.source_manifest, args.release, args.output)
