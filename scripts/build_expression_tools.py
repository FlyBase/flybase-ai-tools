#!/usr/bin/env python3
"""Build a sealed release index of expression patterns, cited observations and associated tools."""
import argparse
import csv
import gzip
import hashlib
import json
import os
import re
import sqlite3
import tempfile
from collections import defaultdict
from contextlib import ExitStack, closing
from functools import lru_cache
from pathlib import Path

INSERT = "INSERT INTO `expression__all__main` VALUES "
VALUE = r"(?:'((?:[^'\\]|\\.)*)'|NULL|(-?\d+))"
ROW = re.compile(r"\(" + ",".join([VALUE] * 13) + r"\)")
ESCAPES = {"n": "\n", "r": "\r", "t": "\t", "0": "\0", "b": "\b", "Z": "\x1a"}
MARKUP = re.compile(r"\s*<cvterm>\s*(FB[a-z]{2}|GO|SO):?(\d+)\s*[=]+.+</cvterm>\s*")
SUFFIX = re.compile(r"\s*;\s*(FB[a-z]{2}|GO|SO):?(\d+)\s*$")
TERM = re.compile(r"(?:FBbt|FBdv|FBcv|DO):\d+")
# These roots are suppressed by the released expression catalog.
ROOTS = {"FBbt:00000000", "FBbt:10000000", "FBdv:00000000", "FBdv:00005259", "FBdv:00007012"}
COLUMNS = ("owner_id", "expression_id", "assay", "stage", "stage_qualifier", "stage_order",
           "anatomy", "anatomy_of", "anatomy_qualifier", "subcellular", "subcellular_qualifier",
           "is_transcript", "publication_ids")
SCHEMA = """
create table metadata(key text primary key,value text not null) without rowid;
create table coordinates(position integer,term text,pattern integer,primary key(position,term,pattern)) without rowid;
create table owners(pattern integer,owner text,primary key(pattern,owner)) without rowid;
create table alleles(owner text,allele text,primary key(owner,allele)) without rowid;
create table components(allele text,combination text,primary key(allele,combination)) without rowid;
create index combination_members on components(combination,allele);
create table observations(pattern integer,owner text,body text,primary key(pattern,owner,body)) without rowid;
"""


def source_rows(path):
    started = False
    with gzip.open(path, "rt", encoding="utf-8") as source:
        for line in source:
            if not line.startswith(INSERT):
                if started and line.startswith("UNLOCK TABLES"):
                    return
                continue
            started = True
            values = line[len(INSERT):].rstrip()
            cursor = 0
            while cursor < len(values):
                match = ROW.match(values, cursor)
                if not match or values[match.end():match.end() + 1] not in (",", ";"):
                    raise ValueError("malformed FlyMart expression row")
                cursor = match.end() + 1
                if match[1] and match[1].startswith(("FBtp", "FBti")):
                    yield tuple(re.sub(r"\\(.)", lambda e: ESCAPES.get(e[1], e[1]), match[i])
                                if match[i] is not None else match[i + 1] for i in range(1, 27, 2))
    raise ValueError("missing or incomplete FlyMart expression table")


def terms_for(row, expand):
    # The catalog folds the anatomy 'of' field into position 3. Unnumbered
    # fragments after a bar are processed as position 1 by the release generator.
    fragments = []
    for pos, col in [(1, 3), (2, 4), (3, 6), (4, 8), (5, 9), (6, 10), (7, 2), (3, 7)]:
        value = re.sub(r"\n+\s*\n+", "\n", row[col] or "").rstrip(" \t\n")
        value = re.sub(r"^[ \t\n]", "", value).replace("\n", " | ")
        if re.search(r"\w", value):
            fragments.append(f"{pos} {value}")
    result = set()
    for part in re.split(r"\s*\|\s*", " | ".join(fragments)):
        pair = re.fullmatch(r"(\d+)[ \t]+(\S.*)", part)
        pos, label = (int(pair[1]), pair[2]) if pair else (1, part)
        if pos <= 6 and label:
            result.update((pos, term) for term in expand(label))
    return frozenset(result)


def expander(maps):
    @lru_cache(maxsize=65536)
    def lookup(source, key):
        match = maps.execute("select value from maps where source=? and id=?", (source, key)).fetchone()
        return match[0].split("\t") if match else []

    @lru_cache(maxsize=65536)
    def expand(label):
        embedded = MARKUP.fullmatch(label) or SUFFIX.search(label)
        key = ":".join(embedded.groups()) if embedded else (lookup("decoder", label) or [label])[0]
        seen, pending = {key}, [key]
        while pending:
            unseen = set(lookup("parents", pending.pop())) - seen
            pending.extend(unseen)
            seen.update(unseen)
        return frozenset(t for t in seen - ROOTS if TERM.fullmatch(t))
    return expand


def source_db(path, release):
    db = sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)
    try:
        meta = dict(db.execute("select key,value from metadata"))
        if any(meta.get(k) != v for k, v in
               [("release", release), ("schema", "1"), ("complete", "true"), ("scope", "full-release")]):
            raise ValueError(f"incorrect source metadata in {path.name}")
    except BaseException:
        db.close()
        raise
    return db


def allele_edges(owner, offsets, catalog):
    pos = offsets.execute("select position from offsets where source='general' and id=?", (owner,)).fetchone()
    if pos is None:
        raise ValueError(f"release expression owner absent from the general catalog: {owner}")
    catalog.seek(pos[0])
    line = catalog.readline()
    if line.split(None, 1)[0].decode() != owner:
        raise ValueError(f"incorrect general catalog offset for {owner}")
    entry = line.split()[1]
    while True:
        relation, _, target = entry.partition(b":")
        if relation == b"associated_with" and re.fullmatch(rb"FBal[0-9]{7}", target):
            yield owner, target.decode()
        line = catalog.readline()
        if not line[:1].isspace() or not line.strip():
            return
        entry = line.split()[0]


def populate(db, args):
    db.executescript(SCHEMA)
    with ExitStack() as stack:
        native, maps, offsets = [stack.enter_context(closing(source_db(path, args.release)))
                                 for path in [args.native, args.maps, args.offsets]]
        catalog = stack.enter_context(args.catalog.open("rb"))
        term_sets = defaultdict(set)
        for statement, pos, term in native.execute("select statement,position,term from terms where position between 1 and 6"):
            term_sets[statement].add((pos, term))
        patterns = {}
        keys = set()
        for statement, owner in native.execute("select statement,id from members order by statement,id"):
            coords = frozenset(term_sets[statement])
            number = patterns.setdefault(coords, len(patterns) + 1)
            keys.add((number, owner))
        db.executemany("insert into coordinates values (?,?,?)",
                       ((pos, term, n) for coords, n in patterns.items() for pos, term in sorted(coords)))
        db.executemany("insert into owners values (?,?)", sorted(keys))
        for owner in sorted({owner for _, owner in keys}):
            db.executemany("insert or ignore into alleles values (?,?)", allele_edges(owner, offsets, catalog))
        expand = expander(maps)
        observed = set()
        for row in source_rows(args.flymart):
            pattern = patterns.get(terms_for(row, expand))
            key = (pattern, row[0])
            if key not in keys:
                raise ValueError(f"cited observation {row[1]} has no matching owner and expression pattern")
            observed.add(key)
            body = dict(zip(COLUMNS, row))
            pubs = re.findall(r"FBrf[0-9]{7}", row[12] or "")
            if not pubs or not re.fullmatch(r"FBex[0-9]{7}", row[1]):
                raise ValueError("missing expression or publication ID")
            body["publication_ids"] = sorted(set(pubs))
            body["is_transcript"] = {"0": False, "1": True, None: None}[row[11]]
            db.execute("insert or ignore into observations values (?,?,?)",
                       (*key, json.dumps(body, ensure_ascii=False, separators=(",", ":"))))
        if not keys or keys != observed:
            raise ValueError("native patterns and cited source observations have different ownership")
    with gzip.open(args.combinations, "rt") as source:
        header = False
        for fields in csv.reader(source, delimiter="\t"):
            if fields and fields[0] == "#FB_id":
                header = fields[2] == "Component_Alleles"
            elif fields and not fields[0].startswith("#"):
                if not header or not re.fullmatch(r"FBco[0-9]{7}", fields[0]):
                    raise ValueError("invalid split-system release record")
                for item in fields[2].split("|"):
                    allele = item.split(";", 1)[0]
                    if not re.fullmatch(r"FBal[0-9]{7}", allele):
                        raise ValueError("invalid component allele in release file")
                    db.execute("insert into components values (?,?)", (allele, fields[0]))
    for table in ["coordinates", "owners", "alleles", "components", "observations"]:
        if not db.execute(f"select 1 from {table} limit 1").fetchone():
            raise ValueError(f"empty {table}")
    db.executemany("insert into metadata values (?,?)", [("release", args.release), ("schema", "1"), ("complete", "true")])
    db.commit()
    db.execute("analyze")
    db.commit()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ["native", "maps", "offsets", "catalog", "flymart", "combinations", "manifest", "output"]:
        parser.add_argument("--" + arg, required=True, type=Path)
    parser.add_argument("--release", required=True)
    args = parser.parse_args()
    manifest = json.loads(args.manifest.read_text())
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", args.release) or manifest["release"] != args.release:
        raise ValueError("manifest release mismatch")
    for key in ["native", "maps", "offsets", "catalog", "flymart", "combinations"]:
        with getattr(args, key).open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != manifest["sha256"][key]:
                raise ValueError(f"release checksum mismatch for {key}")
    with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp:
        candidate = Path(tmp) / "expression.sqlite"
        with closing(sqlite3.connect(candidate)) as db:
            populate(db, args)
        with candidate.open("rb") as sealed:
            os.fsync(sealed.fileno())
        candidate.replace(args.output)
        parent_fd = os.open(args.output.parent, os.O_DIRECTORY)
        try:
            os.fsync(parent_fd)
        finally:
            os.close(parent_fd)


if __name__ == "__main__":
    main()
