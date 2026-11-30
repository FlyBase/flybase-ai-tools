#!/usr/bin/env python3
"""Build the supplemental modENCODE region index from a FlyBase website release."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile

# The original catalog contains exact byte offsets. Export the BDB values
# through the same DB_File interface used by the release's Perl mapper.
READ_INDEX = """
use strict;
use warnings;
use DB_File;
use Fcntl qw(O_RDONLY);
use JSON::PP;
my ($path) = @ARGV;
tie my %db, "DB_File", $path, O_RDONLY, 0, $DB_HASH or die "open $path: $!";
my @subsets = split /\\t/, $db{subsets};
my %offsets;
while (my ($key, $value) = each %db) {
    $offsets{$key} = "$value" if $key =~ /:(?:2L|2R|3L|3R|X|4):offsets(?::[0-9]+)?$/;
}
print encode_json({subsets => \\@subsets, offsets => \\%offsets});
"""
DATASETS = {
    "cell_lines_stranded": ("modencode_cell_lines_stranded", "topoview_celllines_stranded1", "FBlc0000260"),
    "treatments_stranded": ("modencode_treatments_stranded", "topoview_treatments_stranded1", "FBlc0000236"),
}


def sha256(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def displayed_samples(config, track, directory):
    section = re.search(rf"^\[tracks\.{re.escape(track)}\]\s*\n([^\[]*)", config, re.M)
    if section is None:
        raise ValueError(f"Missing track {track}")
    text = section.group(1)
    if not re.search(rf"^datadir\s*=\s*/data/TopoView/{directory}/\s*$", text, re.M):
        raise ValueError(f"Unexpected track source for {track}")
    group = re.search(r"^subsetsorder\s*=\s*MAX[ \t]*\n(.*?)(?=^\s*\w+\s*=|\Z)", text, re.M | re.S)
    if group is None:
        raise ValueError(f"Missing subset order for {track}")
    names = [s for s in group.group(1).split() if not re.fullmatch("-+", s)]
    if not names or len(set(names)) != len(names) or not all(
        re.fullmatch(r"[A-Za-z0-9_+.%@-]{1,126}\.[+-]", s) for s in names
    ):
        raise ValueError(f"Invalid strand-specific sample list for {track}")
    return names


def build(release, topoview, config_path, output):
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release):
        raise ValueError("Invalid release")
    config = config_path.read_text()
    manifest = {"release": release, "config_sha256": sha256(config_path), "datasets": {}}
    # Publish a complete sealed index, never overwrite another release.
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        index = Path(temp) / "index.sqlite"
        db = sqlite3.connect(index)
        try:
            db.executescript("""
                CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
                CREATE TABLE settings(name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
                CREATE TABLE maps(source TEXT, id TEXT, value TEXT NOT NULL, PRIMARY KEY(source,id)) WITHOUT ROWID;
            """)
            db.executemany("INSERT INTO metadata VALUES(?,?)", [
                ("schema", "1"), ("release", release), ("scope", "full-release"), ("complete", "true"),
            ])
            for key, (directory, track, report) in DATASETS.items():
                source = topoview / (directory + "_linear")
                cat, bdb = source / "data.cat", source / "index.bdbhash"
                names = displayed_samples(config, track, directory)
                raw = json.loads(subprocess.check_output(["perl", "-e", READ_INDEX, str(bdb)]))
                wanted = set(names)
                if not wanted.issubset(raw["subsets"]):
                    raise ValueError(f"Track samples absent from {key} BDB")
                rows = []
                size = cat.stat().st_size
                available = set()
                for identifier, value in sorted(raw["offsets"].items()):
                    sample = identifier.partition(":")[0]
                    if sample not in wanted:
                        continue
                    if not value.isdecimal() or not 0 <= int(value) < size:
                        raise ValueError(f"Invalid {key} byte offset")
                    if identifier.endswith(":offsets"):
                        available.add(sample)
                    rows.append((key, identifier, value))
                if available != wanted:
                    raise ValueError(f"No chromosome index for a displayed {key} sample")
                db.executemany("INSERT INTO maps VALUES(?,?,?)", rows)
                settings = {"report": report, "subsets": names, "catalog_bytes": size}
                db.execute("INSERT INTO settings VALUES(?,?)", (key, json.dumps(settings)))
                manifest["datasets"][key] = dict(settings, track=track, index_rows=len(rows),
                                                 data_sha256=sha256(cat), bdb_sha256=sha256(bdb))
            db.commit()
            if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
                raise ValueError("Failed integrity check")
        finally:
            db.close()
        index.chmod(0o444)
        output.hardlink_to(index)
    manifest["index_sha256"] = sha256(output)
    print(json.dumps(manifest, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", required=True)
    parser.add_argument("--topoview", type=Path, required=True)
    parser.add_argument("--track-config", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    build(args.release, args.topoview, args.track_config, args.output)
