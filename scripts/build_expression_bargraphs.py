#!/usr/bin/env python3
"""Build a read-only index of the FlyBase cell-type and microRNA release plots."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import tempfile

# The Berkeley DB also contains presentation keys such as slim_names_order.
DUMP = r"""
use DB_File; use Fcntl qw(O_RDONLY);
tie my %h, "DB_File", $ARGV[0], O_RDONLY, 0, $DB_HASH or die "open: $!";
while (my ($key,$value) = each %h) {
    next unless $key =~ m{/FBgn[0-9]{7}\z};
    $value =~ s/[\r\n]/ /g;
    print "$key\t$value\n" or die "write: $!";
}
"""
STUDIES = {
    "/expression/flycellatlas": "flycellatlas",
    "/expression/mirna-flyatlas2": "mirna_flyatlas2",
    "/expression/mirna-lai/development": "mirna_lai_development",
    "/expression/mirna-lai/tissues": "mirna_lai_tissues",
    "/expression/mirna-lai/cells": "mirna_lai_cell_lines",
}


def measurement(row, single_cell):
    value = float(row["Expression_Value"])
    if not math.isfinite(value) or not row["Category_ID"] or not row["Category_Name"]:
        raise ValueError("Invalid expression measurement")
    result = dict(
        sample=row["Category_ID"],
        label=row["Category_Name"],
        value=value,
        bin_id=int(row["BinID"]),
    )
    if single_cell:
        percent = float(row["Spread_Value"])
        if not 0 <= percent <= 100:
            raise ValueError("Invalid percent expressing")
        result["percent_expressing"] = percent
    return result


def build(db, source, definitions, release, digest):
    db.executescript("""
        CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
        CREATE TABLE studies(section TEXT PRIMARY KEY, info TEXT NOT NULL) WITHOUT ROWID;
        CREATE TABLE profiles(section TEXT NOT NULL, gene TEXT NOT NULL, items TEXT NOT NULL,
                              PRIMARY KEY(section,gene)) WITHOUT ROWID;
    """)
    if set(definitions) != set(STUDIES):
        raise ValueError("Metadata must cover all five expression plots")
    for key, section in STUDIES.items():
        info = definitions[key]
        if not info["bins"] or not info["metadata"] or "pairs" not in info:
            raise ValueError(f"Incomplete metadata for {key}")
        db.execute("INSERT INTO studies VALUES (?,?)", (section, json.dumps(info)))
    seen = set()
    with subprocess.Popen(
        ["perl", "-e", DUMP, str(source)],
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    ) as proc:
        try:
            for line in proc.stdout:
                path, raw = line.split("\t", 1)
                key, gene = path.rsplit("/", 1)
                section = STUDIES.get(key)
                if section is None:
                    continue
                profile = json.loads(raw)
                if profile["FBgn"] != gene:
                    raise ValueError(f"Gene mismatch for {path}")
                items = [
                    measurement(row, section == "flycellatlas")
                    for row in profile["expression"]
                ]
                db.execute(
                    "INSERT INTO profiles VALUES (?,?,?)",
                    (section, gene, json.dumps(items, separators=(",", ":"))),
                )
                if items:
                    seen.add(section)
        finally:
            proc.stdout.close()
        if proc.wait():
            raise ValueError("Failed to read complete expression database")
    if seen != set(STUDIES.values()):
        raise ValueError("One or more expression studies lack populated profiles")
    db.executemany(
        "INSERT INTO metadata VALUES (?,?)",
        [
            ("schema", "1"),
            ("release", release),
            ("source_sha256", digest),
            ("complete", "true"),
        ],
    )


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "--source", type=Path, required=True, help="release ExprBargraphData.bdbhash"
    )
    p.add_argument(
        "--metadata",
        type=Path,
        required=True,
        help="matching plot definitions keyed by release library path",
    )
    p.add_argument("--release", required=True)
    p.add_argument(
        "--manifest",
        type=Path,
        required=True,
        help="release manifest with release, source_sha256 and metadata_sha256",
    )
    p.add_argument("--output", type=Path, required=True)
    args = p.parse_args()
    if not re.fullmatch(r"FB\d{4}_\d{2}", args.release):
        p.error("Invalid FlyBase release")
    manifest = json.loads(args.manifest.read_bytes())
    if manifest["release"] != args.release:
        p.error("Source manifest release mismatch")
    metadata = args.metadata.read_bytes()
    if hashlib.sha256(metadata).hexdigest() != manifest["metadata_sha256"]:
        p.error("Plot metadata digest mismatch")
    definitions = json.loads(metadata)
    with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp:
        # Read exactly the bytes that were checked, even if the release path changes.
        snapshot = Path(tmp) / "input.bdb"
        shutil.copyfile(args.source, snapshot)
        with snapshot.open("rb") as f:
            digest = hashlib.file_digest(f, "sha256").hexdigest()
        if digest != manifest["source_sha256"]:
            p.error("Release file digest mismatch")
        staged = Path(tmp) / "index.sqlite"
        db = sqlite3.connect(staged)
        try:
            with db:
                build(db, snapshot, definitions, args.release, digest)
                db.execute(
                    "INSERT INTO metadata VALUES ('metadata_sha256',?)",
                    (manifest["metadata_sha256"],),
                )
        finally:
            db.close()
        staged.chmod(0o644)
        os.link(staged, args.output)


if __name__ == "__main__":
    main()
