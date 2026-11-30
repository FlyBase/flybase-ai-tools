#!/usr/bin/env python3
"""Build the supplemental regional signal index from a FlyBase website release."""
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
my ($path, $all_references) = @ARGV;
tie my %db, "DB_File", $path, O_RDONLY, 0, $DB_HASH or die "open $path: $!";
my @subsets = split /\\t/, $db{subsets};
my %offsets;
while (my ($key, $value) = each %db) {
    if ($key =~ /:([^:]+):offsets(?::[0-9]+)?$/) {
        $offsets{$key} = "$value" if $all_references || $1 =~ /^(?:2L|2R|3L|3R|X|4)$/;
    }
}
print encode_json({subsets => \\@subsets, offsets => \\%offsets});
"""
DATASETS = {
    "cell_lines_stranded": ("modencode_cell_lines_stranded", "topoview_celllines_stranded1", "FBlc0000260"),
    "treatments_stranded": ("modencode_treatments_stranded", "topoview_treatments_stranded1", "FBlc0000236"),
}

START_SITES = {
    "rampage_tss": ("rampage_tss", ["topoview_rampage_tss_stranded1", "topoview_rampage_tss_stranded2",
                                    "topoview_rampage_tss_stranded5"], "FBlc0000537"),
    "machibase_tss": ("machibase_tss_cage", ["topoview_machibase_tss_cage"], "FBlc0000725"),
}


def sha256(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def displayed_samples(config, track, directory, sample_pattern):
    sections = re.findall(rf"^\[tracks\.{re.escape(track)}\][ \t]*\n(.*?)(?=^\[|\Z)", config, re.M | re.S)
    if not sections:
        raise ValueError(f"Missing track {track}")
    text = sections[-1]
    if not re.search(rf"^datadir\s*=\s*/data/TopoView/{directory}/\s*$", text, re.M):
        raise ValueError(f"Unexpected track source for {track}")
    group = re.search(r"^subsetsorder\s*=\s*MAX[ \t]*\n(.*?)(?=^\s*\w+\s*=|\Z)", text, re.M | re.S)
    if group is None:
        raise ValueError(f"Missing subset order for {track}")
    names = [s for s in group.group(1).split() if not re.fullmatch("-+", s)]
    if not names or len(set(names)) != len(names) or not all(
        re.fullmatch(sample_pattern, s) for s in names
    ):
        raise ValueError(f"Invalid strand-specific sample list for {track}")
    return names


def native_tracks(path, release, config):
    """Join each published sample/file mapping to its source and check the active viewer group."""
    catalog = json.loads(path.read_text())
    if catalog["release"] != release:
        raise ValueError("Native signal track metadata release mismatch")
    result = {}
    # These tracks already have modENCODE regional queries or categorical interval retrieval.
    other_sources = {"modencode_30devstages", "modencode_tissues_stranded",
                     "chromatin_domains_kc", "chromatin_domains_s2", "chromatin_domains_bg3"}
    other_sources.update(directory for directory, _, _ in DATASETS.values())
    configured = {}
    for selector, section in re.findall(r"^\[tracks\.([^]]+)\][ \t]*\n(.*?)(?=^\[|\Z)", config, re.M | re.S):
        directory = re.search(r"^datadir\s*=\s*/data/TopoView/([^\n]+?)/\s*$", section, re.M)
        if directory:
            configured[selector] = directory.group(1)
    expected = {selector for selector, directory in configured.items() if directory not in other_sources}
    if not expected or set(catalog["tracks"]) != expected:
        raise ValueError("Native track catalog and configured selectors differ")
    for selector, track in catalog["tracks"].items():
        source = catalog["sources"][track["source"]]
        names = displayed_samples(config, selector, source["directory"], r"[A-Za-z0-9_.+%@-]{1,128}")
        samples = track["samples"]
        if not isinstance(samples, dict) or not all(isinstance(value, str) and value for value in samples.values()):
            raise ValueError(f"Invalid native sample mapping for {selector}")
        if names != list(samples):
            raise ValueError(f"Native sample membership or order changed for {selector}")
        result[selector] = {**source, **track, "track": selector}
    return result


def build(release, topoview, config_path, output, group="modencode", native_catalog=None, reference_index=None):
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release):
        raise ValueError("Invalid release")
    config = config_path.read_text()
    manifest = {"release": release, "config_sha256": sha256(config_path), "datasets": {}}
    reference_lengths = {}
    if group == "start-sites":
        if reference_index is None:
            raise ValueError("start-sites requires the matching release FASTA --reference-index")
        for line in reference_index.read_text().splitlines():
            name, length, *_ = line.split("\t")
            if name in reference_lengths or not length.isdecimal() or int(length) < 1:
                raise ValueError("Invalid or duplicate FASTA reference")
            reference_lengths[name] = int(length)
        if not reference_lengths:
            raise ValueError("Empty FASTA index")
        manifest["reference_fai_sha256"] = sha256(reference_index)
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
            datasets = START_SITES if group == "start-sites" else DATASETS
            for key, (directory, selections, report) in datasets.items():
                source = topoview / (directory + "_linear")
                cat, bdb = source / "data.cat", source / "index.bdbhash"
                tracks = selections if isinstance(selections, list) else [selections]
                pattern = {"rampage_tss": r"GSM[0-9]+_[A-Za-z0-9_+.-]+_[+-]",
                           "machibase_tss": r"[A-Za-z0-9_]+_(?:plus|minus)"}.get(
                               key, r"[A-Za-z0-9_+.%@-]{1,126}\.[+-]")
                names = [n for track in tracks for n in displayed_samples(config, track, directory, pattern)]
                if len(set(names)) != len(names):
                    raise ValueError(f"Duplicate sample across {key} tracks")
                raw = json.loads(subprocess.check_output(["perl", "-e", READ_INDEX, str(bdb), str(int(group == "start-sites"))]))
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
                    if reference_lengths and identifier.split(":")[1] not in reference_lengths:
                        raise ValueError(f"Unrecognized release reference in {identifier}")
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
                manifest["datasets"][key] = dict(settings, tracks=tracks, index_rows=len(rows),
                                                 data_sha256=sha256(cat), bdb_sha256=sha256(bdb))
                if len(tracks) == 1:
                    manifest["datasets"][key]["track"] = tracks[0]
            if group == "start-sites":
                if native_catalog is None:
                    raise ValueError("start-sites requires the release's --native-catalog")
                db.execute("INSERT INTO settings VALUES(?,?)", ("reference_lengths", json.dumps(reference_lengths, sort_keys=True)))
                tracks = native_tracks(native_catalog, release, config)
                db.execute("INSERT INTO settings VALUES(?,?)", ("native_tracks", json.dumps(tracks, sort_keys=True)))
                manifest["native_catalog_sha256"] = sha256(native_catalog)
                manifest["native_tracks"] = len(tracks)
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
    parser.add_argument("--group", choices=["modencode", "start-sites"], default="modencode")
    parser.add_argument("--native-catalog", type=Path, help="Release-specific native track source metadata (start-sites group)")
    parser.add_argument("--reference-index", type=Path, help="Reference FASTA .fai for start-site coordinate validation")
    args = parser.parse_args()
    build(args.release, args.topoview, args.track_config, args.output, args.group, args.native_catalog, args.reference_index)
