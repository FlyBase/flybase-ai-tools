"""Project the selected original QueryBuilder editor autocomplete catalogs."""
import argparse
from contextlib import closing
from hashlib import file_digest, sha256
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile

from build_query_field_catalog import field_catalog

DATA = Path(__file__).resolve().parents[1] / "mcp/data"
FIELDS = tuple((DATA / "query_field_autocomplete_fields.txt").read_text().splitlines())
FIELD_CATALOG = DATA / "query_field_catalog.json"
SCHEMA = DATA / "query_field_autocomplete_schema.sql"
MAX_RAW_BYTES = 12 * 1024 * 1024
MAX_OFFSET_BYTES = 1024 * 1024
BERKELEY_KEYS = r"""
use strict;
use warnings;
use DB_File;
use Fcntl qw(O_RDONLY);
binmode STDOUT, ':raw';
my @delimiter = ('\\--','{--','(--','[--',':--',' --','}--',')--',']--','---');
tie my %index, 'DB_File', $ARGV[0], O_RDONLY, 0, $DB_HASH or die "open dictionary index: $!";
while (my ($key,$offset) = each %index) {
    my $marker = grep { index($key, $_) == 0 } @delimiter;
    next unless length($key) && length($key) <= ($marker ? 15 : 12);
    print unpack('H*',$key), "\t", unpack('H*',$offset), "\n";
}
untie %index;
"""


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def verified_catalog(query_ui):
    expected = field_catalog(query_ui)
    bundled = FIELD_CATALOG.read_bytes()
    if expected != json.loads(bundled):
        raise ValueError("autocomplete website fields differ from the bundled release catalog")
    known_fields = {f["field"] for row in expected["datasets"] for f in row["fields"]}
    if len(set(FIELDS)) != len(FIELDS) or not set(FIELDS) <= known_fields:
        raise ValueError("invalid autocomplete field inventory")
    root = json.loads((query_ui / "query-ui.json").read_bytes())
    if root["schema"] != 1:
        raise ValueError("invalid autocomplete website source manifest schema")
    entries = {f["file"]: f for f in root["files"]}
    if len(entries) != len(root["files"]):
        raise ValueError("duplicate source manifest entries")
    return expected["release"], sha256(bundled).hexdigest(), entries


def checked_source(root, field, ui, offset_manifest):
    filename = f"{field}.full.dict"
    raw_file = root / filename
    index = root / f"{filename}.bdbhash"
    runtime = offset_manifest[f"indices/FBSQLdicts/{filename}"]
    reference = ui[f"dictionaries/{filename}"]
    if not 0 < raw_file.stat().st_size <= MAX_RAW_BYTES:
        raise ValueError(f"invalid autocomplete source size for {field}")
    raw = raw_file.read_bytes()
    raw.decode("utf-8")
    expected_hash = sha256(raw).hexdigest()
    offset_hash = digest(index)
    if (
        not runtime["available"] or reference["sha256"] != expected_hash
        or runtime["raw_sha256"] != expected_hash or reference["bytes"] != len(raw)
        or runtime["raw_bytes"] != len(raw) or runtime["index_sha256"] != offset_hash
    ):
        raise ValueError(f"autocomplete source does not match the website manifests for {field}")
    return raw, index, runtime["entries"], expected_hash, offset_hash


def check_offset(raw, data):
    if not 0 < len(data) <= MAX_OFFSET_BYTES:
        raise ValueError("invalid autocomplete offset-list size")
    for value in data.split(b"\t"):
        if not value.isdigit() or len(value) > 20:
            raise ValueError("invalid autocomplete byte offset")
        offset = int(value)
        if offset >= len(raw) or (offset and raw[offset-1] != 10):
            raise ValueError("autocomplete offset does not begin a source row")


def project_offsets(index, raw, work):
    exporter = subprocess.Popen(
        ["perl", "-e", BERKELEY_KEYS, "--", str(index)], stdout=subprocess.PIPE,
    )
    ordered = None
    try:
        ordered = subprocess.Popen(
            ["sort", "-t", "\t", "-k1,1", "-S", "64M", "-T", str(work)],
            stdin=exporter.stdout, stdout=subprocess.PIPE, env={**os.environ,"LC_ALL":"C"},
        )
        exporter.stdout.close()
        previous = b""
        for line in ordered.stdout:
            encoded_key, encoded_value = line.rstrip(b"\n").split(b"\t")
            key = bytes.fromhex(encoded_key.decode("ascii"))
            if key <= previous or len(key) > 15:
                raise ValueError("invalid or duplicate autocomplete lookup key")
            previous = key
            value = bytes.fromhex(encoded_value.decode("ascii"))
            check_offset(raw, value)
            yield key, value
        if ordered.wait() != 0 or exporter.wait() != 0:
            raise ValueError(f"could not project {index.name}")
    finally:
        exporter.stdout.close()
        if ordered is not None:
            ordered.stdout.close()
        for process in (ordered, exporter):
            if process is not None:
                if process.poll() is None:
                    process.kill()
                process.wait()


def build(query_ui, root, source_manifest, output):
    release, fields_digest, ui = verified_catalog(query_ui)
    source = json.loads(source_manifest.read_bytes())["dictionaries"]
    manifests = {row["name"]: row for row in source}
    if output.exists() or len(source) != len(manifests):
        raise ValueError("autocomplete output exists or source manifest has duplicate entries")
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        work = Path(tmp)
        path = work / "autocomplete.sqlite"
        with closing(sqlite3.connect(path)) as db, db:
            db.execute("PRAGMA page_size=4096")
            db.execute("PRAGMA max_page_count=65536")
            if db.execute("PRAGMA journal_mode=DELETE").fetchone() != ("delete",):
                raise ValueError("autocomplete index requires rollback journal mode")
            db.execute("PRAGMA foreign_keys=ON")
            db.executescript(SCHEMA.read_text())
            counts = {}
            for id_, field in enumerate(FIELDS,1):
                raw, index, expected, raw_hash, offset_hash = checked_source(root,field,ui,manifests)
                db.execute("INSERT INTO dictionaries VALUES (?,?,?,?)", (id_,field,raw,expected))
                count = db.executemany("INSERT INTO offsets VALUES (?,?,?)",
                    ((id_,key,offset) for key,offset in project_offsets(index,raw,work))).rowcount
                if count != expected or count <= 0:
                    raise ValueError(f"autocomplete offset count differs for {field}: {count} vs {expected}")
                counts[field] = {"offset_count":count,"raw_bytes":len(raw),"raw_sha256":raw_hash,
                                 "offset_source_sha256":offset_hash}
            metadata = {"schema":"1","scope":"website-querybuilder-autocomplete","release":release,"complete":"true",
                        "field_catalog_sha256":fields_digest,"lookup_key_bytes":"12","dictionary_count":str(len(counts)),
                        "offset_count":str(sum(record["offset_count"] for record in counts.values())),
                        "source_manifest_sha256":digest(source_manifest),"query_ui_sha256":digest(query_ui/"query-ui.json")}
            db.executemany("INSERT INTO metadata VALUES (?,?)", sorted(metadata.items()))
            if db.execute("PRAGMA quick_check").fetchone() != ("ok",):
                raise ValueError("autocomplete SQLite integrity check failed")
        path.chmod(0o444)
        size, fingerprint = path.stat().st_size, digest(path)
        os.link(path,output)
    return {**metadata,"fields":counts,"sqlite_bytes":size,"sqlite_sha256":fingerprint}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("query-ui", "dictionaries", "source-manifest", "output"):
        parser.add_argument("--"+option, required=True, type=Path)
    args = parser.parse_args()
    receipt = build(args.query_ui,args.dictionaries,args.source_manifest,args.output)
    print(json.dumps(receipt,indent=2,sort_keys=True))
