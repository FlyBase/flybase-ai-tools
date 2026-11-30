#!/usr/bin/env python3
"""Build a sealed index from the fixed Dmel JBrowse interval assets."""
import argparse
import gzip
import hashlib
import json
import re
import sqlite3
import tempfile
from pathlib import Path

SITE = "https://flybase-jbrowse.s3.amazonaws.com"
JBROWSE = Path("jbrowse/data/json/dmel")
REFERENCE = JBROWSE / "fasta/dmel-all-chromosome.fa.gz.fai"
TRACKS = (
    ("repeat_region", "Repeat region (RepeatMasker)", "gff3", JBROWSE / "gff/repeat_region.gff.gz", "gff/repeat_region.gff.gz"),
    ("rescue_fragment", "Rescue fragment", "gff3", JBROWSE / "gff/rescue_fragment.gff.gz", "gff/rescue_fragment.gff.gz"),
    ("agr_variants", "FlyBase mutations and variants on Alliance", "vcf", Path("VCF/agr_variants/fly-latest.vcf.gz"), "static/VCF/agr_variants/fly-latest.vcf.gz"),
)
ASSOCIATED_FILES = "https://s3ftp.flybase.org/flybase/associated_files"
STATES = (
    ("chromatin_domains_kc", "Kc167 chromatin domains (5 states)", "chado_tsv",
     "Chromatin_types_NKI.Kc167.tsv", "https://flybase.org/reports/FBlc0000187"),
    ("chromatin_domains_bg3", "BG3 chromatin domains (9 states)", "bed",
     "r6_liftedover_DataS5_Chromatin9state.BG3.bed.gz", f"{ASSOCIATED_FILES}/r6_liftedover_DataS5_Chromatin9state.BG3.bed.gz"),
    ("chromatin_domains_s2", "S2 chromatin domains (9 states)", "bed",
     "r6_liftedover_DataS5_Chromatin9state.S2.bed.gz", f"{ASSOCIATED_FILES}/r6_liftedover_DataS5_Chromatin9state.S2.bed.gz"),
)
# Keep in sync with the runtime page budget. A complete row must fit.
RECORD_BYTE_BUDGET = 256 * 1024 - 4096
SCHEMA = """
create table metadata (key text primary key, value text not null) without rowid;
create table chromosomes (name text primary key, bases integer not null) without rowid;
create table tracks (
    id text primary key, label text not null, format text not null,
    url text not null, sha256 text not null, maximum_span integer not null
) without rowid;
create table records (
    track text not null, chromosome text not null, start integer not null,
    ordinal integer not null, end integer not null, strand text, record text not null,
    primary key (track, chromosome, start, ordinal)
) without rowid;
"""


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def read_reference(path):
    sizes = {}
    with path.open(encoding="utf-8") as ref:
        for row in ref:
            name, bases, *_ = row.rstrip("\n").split("\t")
            if name in sizes or not name or int(bases) < 1:
                raise ValueError(f"invalid or duplicate reference sequence {name!r}")
            sizes[name] = int(bases)
    return sizes


def read_records(path, track, format_, sizes):
    opener = gzip.open if path.suffix == ".gz" else open
    with opener(path, "rt", encoding="utf-8") as handle:
        for ordinal, line in enumerate(handle, 1):
            line = line.rstrip("\n")
            if line.startswith("#") or not line:
                continue
            fields = line.split("\t")
            try:
                if format_ == "gff3":
                    chromosome, _provider, _kind, start, end, _score, strand, _phase, _attributes = fields
                    start, end = int(start), int(end)
                    if strand not in {"+", "-", ".", "?"}:
                        raise ValueError(f"invalid GFF3 strand {strand!r}")
                elif format_ in {"bed", "chado_tsv"}:
                    if format_ == "bed":
                        chromosome, start, end, state = fields
                        if state not in set("123456789"):
                            raise ValueError(f"unknown nine-state model assignment {state!r}")
                    else:
                        chromosome, start, end, state, domain = fields
                        if state not in {"BLACK", "BLUE", "GREEN", "RED", "YELLOW"} or not re.fullmatch(r"FBsf[0-9]+", domain):
                            raise ValueError("invalid Kc167 state or domain ID")
                    start, end, strand = int(start) + 1, int(end), None
                else:
                    chromosome, start, _id, reference, _alt, _quality, _filter, info = fields
                    start = int(start)
                    if not reference or reference == ".":
                        raise ValueError("missing VCF REF")
                    explicit_end = next((token[4:] for token in info.split(";") if token.startswith("END=")), None)
                    end = int(explicit_end) if explicit_end is not None else start + len(reference) - 1
                    strand = None
                if not 1 <= start <= end <= sizes.get(chromosome, 0):
                    raise ValueError("record interval is outside the reference")
                payload = {"start": start, "end": end, "record": line}
                if strand is not None:
                    payload["strand"] = strand
                payload_bytes = len(json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode())
                if payload_bytes + 1 > RECORD_BYTE_BUDGET:
                    raise ValueError("complete row exceeds the public response budget")
            except ValueError as error:
                raise ValueError(f"{path}:{ordinal}: {error}") from error
            yield track, chromosome, start, ordinal, end, strand, line


def build(root, release, output, chromatin_dir=None):
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release):
        raise ValueError(f"invalid FlyBase release {release!r}")
    reference_path = root / REFERENCE
    sizes = read_reference(reference_path)
    receipt = {
        "release": release,
        "reference_sha256": sha256(reference_path),
        "reference_count": len(sizes),
        "tracks": {},
    }
    # Stage beside the output so a failed build cannot replace a usable file.
    with tempfile.TemporaryDirectory(dir=output.parent) as temporary:
        staged = Path(temporary) / output.name
        with sqlite3.connect(staged) as db:
            db.executescript(SCHEMA)
            db.executemany("insert into chromosomes values (?,?)", sizes.items())
            inputs = [(track, label, fmt, root / relative, f"{SITE}/{url}")
                      for track, label, fmt, relative, url in TRACKS]
            if chromatin_dir is not None:
                inputs.extend((track, label, fmt, chromatin_dir / filename, url)
                              for track, label, fmt, filename, url in STATES)
            for track, label, format_, path, url in inputs:
                digest = sha256(path)
                db.executemany("insert into records values (?,?,?,?,?,?,?)", read_records(path, track, format_, sizes))
                count, maximum_span = db.execute(
                    "select count(*),max(end-start+1) from records where track=?", (track,)
                ).fetchone()
                if not count:
                    raise ValueError(f"empty track {track}")
                db.execute("insert into tracks values (?,?,?,?,?,?)", (track, label, format_, url, digest, maximum_span))
                receipt["tracks"][track] = {
                    "format": format_, "url": url, "input_sha256": digest,
                    "rows": count, "maximum_span": maximum_span,
                }
            db.executemany("insert into metadata values (?,?)", (
                ("schema", "1"), ("release", release), ("complete", "true"),
                ("reference_sha256", receipt["reference_sha256"]),
            ))
            if db.execute("pragma quick_check").fetchall() != [("ok",)]:
                raise ValueError("release index failed SQLite quick_check")
        db.close()
        staged.chmod(0o444)
        staged.replace(output)
    receipt["index_bytes"] = output.stat().st_size
    receipt["index_sha256"] = sha256(output)
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", type=Path, required=True, help="Pinned FlyBase website data directory")
    parser.add_argument("--release", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--chromatin-dir", type=Path, help="Directory with the Kc167 Chado export and both nine-state BED files")
    args = parser.parse_args()
    print(json.dumps(build(args.source_root, args.release, args.output, args.chromatin_dir), indent=2))


if __name__ == "__main__":
    main()
