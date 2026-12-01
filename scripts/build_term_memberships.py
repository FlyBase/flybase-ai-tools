#!/usr/bin/env python3
"""Build the release index for published ontology memberships and annotation statements."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile

TERM = re.compile(rb"[A-Za-z][A-Za-z0-9_]*:[0-9]+")
ENTITY = re.compile(rb"(FBgn|FBgg|FBim)[0-9]{7}")
ANNOTATED_RECORD = re.compile(rb"(FB[a-z]{2})[0-9]{1,12}")
FIELD = re.compile(rb"(fb[a-z]{2}-[A-Z0-9_]+):(.+)")
TERM_PART = re.compile(rb"(?:[A-Za-z_]+:|!)?([A-Za-z][A-Za-z0-9_]*:[0-9]+)")
FILES = ["GODecoder.bdbhash", "children.bdbhash", "cvassobjects.cat"]
SCHEMA = """
create table metadata (key text primary key, value text not null) without rowid;
create table terms (id text primary key) without rowid;
create table children (parent text, child text, primary key(parent,child)) without rowid;
create table members (term text, class text, id text, primary key(term,class,id)) without rowid;
create table annotation_groups (
    key text primary key, field text, parts text not null, class_counts text not null
) without rowid;
create table annotation_terms (
    term text, kind text, key text, primary key(term,kind,key)
) without rowid;
create table annotation_records (
    key text, class text, width integer not null, records blob not null, primary key(key,class)
) without rowid;
"""
# DB_File is part of the release environment. Emit only ASCII IDs. The child
# graph also holds gene-group trees, separate from the ontology term graph.
DUMP = r"""
use strict;
use warnings;
use DB_File;
use Fcntl qw(O_RDONLY);
my ($file, $mode) = @ARGV;
tie my %records, 'DB_File', $file, O_RDONLY, 0, $DB_HASH or die "$file: $!";
for my $term (sort keys %records) {
    next unless $term =~ /\A[A-Za-z][A-Za-z0-9_]*:[0-9]+\z/;
    if ($mode eq 'terms') {
        my ($name) = split /\t/, $records{$term}, 2;
        print "$term\t$name\n";
        next;
    }
    for my $child (split /\t/, $records{$term}) {
        die "unexpected child of $term" unless $child =~ /\A[A-Za-z][A-Za-z0-9_]*:[0-9]+\z/;
        print "$term\t$child\n";
    }
}
"""


def bdb_rows(path, table):
    data = subprocess.check_output(["perl", "-e", DUMP, str(path), table])
    return (line.split("\t") for line in data.decode("utf-8").split("\n") if line)


def catalog_term_ids(path):
    # Some released positive associations use IDs lacking a decoder label.
    with path.open("rb") as stream:
        for line in stream:
            if TERM.fullmatch(key := line.rstrip(b"\r\n")):
                yield (key.decode("ascii"),)


def memberships(path):
    term = None
    with path.open("rb") as stream:
        for line in stream:
            if not line[:1].isspace():
                key = line.rstrip(b"\r\n")
                # Negated and compound keys are distinct from a positive term.
                term = key.decode("ascii") if TERM.fullmatch(key) else None
            elif term:
                for word in line.split():
                    hit = ENTITY.fullmatch(word)
                    if hit:
                        yield term, hit[1].decode("ascii"), word.decode("ascii")


def catalog_groups(path):
    """Read each complete native heading and its associated report identifiers."""
    key = None
    with path.open("rb") as stream:
        for line in stream:
            if not line[:1].isspace():
                if key is not None:
                    yield key, records
                key = line.rstrip(b"\r\n")
                records = []
            else:
                records.extend(line.split())
    if key is not None:
        yield key, records


def index_annotations(db, catalog, names):
    for key, ids in catalog_groups(catalog):
        field = FIELD.fullmatch(key.split(b"|", 1)[0])
        # Field headings with several parts are search-index keys.
        if field and (b"|" in key or not TERM.fullmatch(field[2])):
            continue

        parts = []
        terms = set()
        for atom in (field[2] if field else key).split(b"|"):
            part = {"value": atom.decode("utf-8")}
            if term := TERM_PART.fullmatch(atom):
                term_id = term[1].decode("ascii")
                terms.add(term_id)
                part["term_id"] = term_id
                if term_id in names:
                    part["name"] = names[term_id]
            parts.append(part)
        if not terms:
            continue

        attributes = {}
        for identifier in ids:
            match = ANNOTATED_RECORD.fullmatch(identifier)
            if not match:
                raise ValueError(f"invalid annotation record {identifier!r} under {key!r}")
            attributes.setdefault(match[1].decode("ascii"), set()).add(identifier)
        key = key.decode("utf-8")
        kind = "field" if field else "statement"
        field_name = field[1].decode("ascii") if field else None
        db.execute("insert into annotation_groups values(?,?,?,?)", (
            key, field_name, json.dumps(parts, ensure_ascii=False),
            json.dumps({k: len(v) for k, v in attributes.items()}, sort_keys=True),
        ))
        db.executemany("insert into annotation_terms values(?,?,?)",
                       ((term, kind, key) for term in sorted(terms)))
        for record_class, records in attributes.items():
            # The release has different ID widths by class. Within each
            # posting list and class, a fixed width permits bounded SQL slices.
            ordered = sorted(records)
            width = len(ordered[0])
            if len(ordered[-1]) != width or any(len(record) != width for record in ordered):
                raise ValueError(f"inconsistent {record_class} ID widths under {key}")
            db.execute("insert into annotation_records values(?,?,?,?)",
                       (key, record_class, width, b"".join(ordered)))


def build(root, release, output):
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release):
        raise ValueError("invalid release")
    checksums = {}
    for name in FILES:
        with (root / name).open("rb") as source:
            checksums[name] = hashlib.file_digest(source, "sha256").hexdigest()
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        staged = Path(tmp) / "index.sqlite"
        db = sqlite3.connect(staged)
        try:
            with db:
                db.executescript(SCHEMA)
                names = dict(bdb_rows(root / FILES[0], "terms"))
                db.executemany("insert into terms values (?)", ((term,) for term in names))
                index_annotations(db, root / FILES[2], names)
                if not db.execute("select 1 from terms limit 1").fetchone():
                    raise ValueError("empty release term dictionary")
                db.executemany("insert or ignore into children values (?,?)", bdb_rows(root / FILES[1], "children"))
                db.executemany("insert or ignore into members values (?,?,?)", memberships(root / FILES[2]))
                db.executemany("insert or ignore into terms values (?)", catalog_term_ids(root / FILES[2]))
                db.execute("insert or ignore into terms select parent from children union select child from children")
                counts = dict(db.execute("select class,count(*) from members group by class"))
                if set(counts) != {"FBgn", "FBgg", "FBim"}:
                    raise ValueError("incomplete release membership classes")
                if not db.execute("select 1 from children limit 1").fetchone():
                    raise ValueError("empty release hierarchy")
                db.executemany("insert into metadata values (?,?)", [
                    ("schema", "term_memberships_v2"), ("release", release),
                    *checksums.items(),
                ])
                if db.execute("pragma quick_check").fetchall() != [("ok",)]:
                    raise ValueError("invalid release SQLite file")
        finally:
            db.close()
        staged.replace(output)
    return {"release": release, "input_sha256": checksums, "membership_counts": counts}


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--gobo-dir", type=Path, required=True)
    cli.add_argument("--release", required=True)
    cli.add_argument("--output", type=Path, required=True)
    args = cli.parse_args()
    print(json.dumps(build(args.gobo_dir, args.release, args.output), indent=2))
