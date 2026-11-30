"""Build report lookups from the FlyBase/Alliance release VCF used by the website."""
import argparse
import gzip
import hashlib
import json
from pathlib import Path
import re
import shutil
import sqlite3
import tempfile

SCHEMA = """
create table metadata(release text not null, schema_version integer not null, source_sha256 text not null);
create table variants(ordinal integer primary key, chromosome text not null, position integer not null, identifier text not null);
create table owners(id text not null, ordinal integer not null, primary key(id, ordinal)) without rowid;
create table effects(ordinal integer not null, slot integer not null, transcript text not null, symbol text not null,
                    consequences text not null, impact text not null, primary key(ordinal, slot)) without rowid;
"""


def values(info, key):
    return info[key].split(",") if info.get(key) else []


def flybase_id(value, prefix):
    identifier = value.removeprefix("FB:")
    if not re.fullmatch(prefix + r"[0-9]{7}", identifier):
        raise ValueError(f"invalid {prefix} identifier {value!r}")
    return identifier


def ingest(db, path):
    count = 0
    with gzip.open(path, "rt", encoding="utf-8") as stream:
        for line in stream:
            if line.startswith("#"):
                continue
            chrom, pos, identifier, _, _, _, _, raw = line.rstrip("\r\n").split("\t")
            # The release formatter uses quoted INFO values; symbols can contain semicolons.
            if not raw.endswith('"'):
                raise ValueError("unterminated FlyBase VCF INFO value")
            fields = [token.partition('="') for token in raw.removesuffix('"').split('";')]
            if any(not sep for _, sep, _ in fields):
                raise ValueError("unsupported FlyBase VCF INFO format")
            info = {key: value for key, _, value in fields}
            count += 1
            if not chrom or int(pos) < 1 or not identifier:
                raise ValueError(f"invalid variant on source row {count}")
            db.execute("insert into variants values (?,?,?,?)", (count, chrom, int(pos), identifier))
            owners = {flybase_id(val, prefix) for key, prefix in
                      (("allele_ids", "FBal"), ("allele_of_gene_ids", "FBgn"))
                      for val in values(info, key)}
            db.executemany("insert into owners values (?,?)", ((key, count) for key in sorted(owners)))
            columns = [values(info, key) for key in ("allele_of_transcript_gff3_ids",
                       "allele_of_transcript_gff3_names", "transcriptLevelConsequence", "transcriptImpact")]
            # Keep the published positional pairing. Misaligned columns cannot safely be interpreted.
            for slot, (term, symbol, effects, impact) in enumerate(zip(*columns, strict=True)):
                if not (symbol and impact and all(effects.split("|"))):
                    raise ValueError(f"incomplete consequence on source row {count}")
                db.execute("insert into effects values (?,?,?,?,?,?)",
                           (count, slot, flybase_id(term, "FBtr"), symbol, effects, impact))
    if count == 0:
        raise ValueError("empty variant source")
    return count


def build(path, release, output):
    if not re.fullmatch(r"FB[0-9]{4}_[0-9]{2}", release):
        raise ValueError("invalid release identifier")
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        staged = Path(tmp) / "variants.sqlite"
        # Keep the digest and parsed bytes tied to the same build input.
        snapshot = Path(tmp) / "input.vcf.gz"
        shutil.copyfile(path, snapshot)
        with snapshot.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        db = sqlite3.connect(staged)
        try:
            db.executescript(SCHEMA)
            with db:
                count = ingest(db, snapshot)
                db.execute("insert into metadata values (?,1,?)", (release, digest))
            if db.execute("pragma quick_check").fetchall() != [("ok",)]:
                raise ValueError("invalid SQLite index")
        finally:
            db.close()
        staged.chmod(0o444)
        with staged.open("rb") as stream:
            output_digest = hashlib.file_digest(stream, "sha256").hexdigest()
        staged.replace(output)
    return {"release": release, "variants": count, "source_sha256": digest, "output_sha256": output_digest}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--vcf", required=True, type=Path)
    parser.add_argument("--release", required=True)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    print(json.dumps(build(args.vcf, args.release, args.output)))
