#!/usr/bin/env python3
"""Build the release index for published ontology subtree and image membership."""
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
FILES = ["GODecoder.bdbhash", "children.bdbhash", "cvassobjects.cat"]
SCHEMA = """
create table metadata (key text primary key, value text not null) without rowid;
create table terms (id text primary key) without rowid;
create table children (parent text, child text, primary key(parent,child)) without rowid;
create table members (term text, class text, id text, primary key(term,class,id)) without rowid;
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
    if ($mode eq 'terms') { print "$term\n"; next; }
    for my $child (split /\t/, $records{$term}) {
        die "unexpected child of $term" unless $child =~ /\A[A-Za-z][A-Za-z0-9_]*:[0-9]+\z/;
        print "$term\t$child\n";
    }
}
"""


def bdb_rows(path, table):
    data = subprocess.check_output(["perl", "-e", DUMP, str(path), table])
    return (line.split("\t") for line in data.decode("ascii").splitlines())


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
                db.executemany("insert into terms values (?)", bdb_rows(root / FILES[0], "terms"))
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
                    ("schema", "term_memberships_v1"), ("release", release),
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
