"""Load the published Dmel CytoSearch/GBrowse gene exon counts."""
from hashlib import sha256
import json
import re

ARMS = ("X", "2L", "2R", "3L", "3R", "4")
EXON_FIELD = "gbrowse_exon_count"
EXON_ATTRIBUTE = re.compile(rb"(?:^|;)NExons=([1-9][0-9]*);", re.I)
GENE = re.compile(rb"FBgn[0-9]{7}")


def read_gbrowse_exons(root, expected_digest, release):
    payload = (root / "query-gbrowse.json").read_bytes()
    digest = sha256(payload).hexdigest()
    if digest != expected_digest:
        raise ValueError("GBrowse catalog manifest checksum mismatch")
    manifest = json.loads(payload)
    if (manifest["schema"], manifest["release"], manifest["scope"]) != (
        1, release, "full-six-chromosome-catalogs"
    ):
        raise ValueError("GBrowse catalog release, scope or schema mismatch")

    rows = {}
    for chromosome in ARMS:
        filename = f"{chromosome}.tsv"
        payload = (root / filename).read_bytes()
        if manifest["files"][filename] != {"bytes": len(payload), "sha256": sha256(payload).hexdigest()}:
            raise ValueError(f"GBrowse source checksum mismatch for {filename}")
        for line in payload.split(b"\n"):
            if b"nexons=" not in line.lower():
                continue
            fields = line.rstrip(b"\r").split(b"\t")
            if (len(fields) not in (6, 7) or fields[0] != b"gene" or
                fields[3] in (b"", b"-") or not GENE.fullmatch(fields[4])):
                raise ValueError(f"invalid GBrowse exon-count gene row in {filename}")
            attributes = fields[6] if len(fields) == 7 else fields[5]
            match = EXON_ATTRIBUTE.search(attributes)
            if not match or attributes.lower().count(b"nexons=") != 1:
                raise ValueError(f"invalid published scalar GBrowse exon count in {filename}")
            identifier = fields[4].decode("ascii")
            count = int(match[1])
            if count >= 2**31 or identifier in rows:
                raise ValueError(f"duplicate or out-of-range GBrowse exon count for {identifier}")
            rows[identifier] = chromosome, count
    return digest, rows


def build_gbrowse_exons(db, root, expected_digest, release):
    digest, source = read_gbrowse_exons(root, expected_digest, release)
    native_dmel = {identifier for identifier, in db.execute("""
        SELECT CAST(id AS TEXT) FROM native_species.members
        WHERE species='Dmel' AND id>=? AND id<? AND length(value)>0 AND value<>x'30'
    """, (b"FBgn", b"FBgn:"))}
    active_genes = dict(db.execute("""
        SELECT id, location_arm FROM records
        WHERE data_class='gene' AND species='Dmel' AND species_member=1
    """))
    values = []
    for identifier, (chromosome, count) in sorted(source.items()):
        if identifier not in native_dmel:
            if identifier in active_genes:
                raise ValueError(f"GBrowse exon-count gene is absent from native Dmel membership: {identifier}")
            continue
        if active_genes.get(identifier) != chromosome:
            raise ValueError(f"active GBrowse exon-count gene does not match QueryBuilder record: {identifier}")
        values.append((identifier, EXON_FIELD, count))
    if not values:
        raise ValueError("GBrowse catalog has no published counts for active Dmel genes")
    db.executemany("INSERT INTO named_values VALUES (?,?,?)", values)
    db.execute("INSERT INTO field_catalog VALUES ('gene',?,?,?,?)", (
        EXON_FIELD, "Published GBrowse gene exon count", "gbrowse-exonn", len(values),
    ))
    db.execute("INSERT INTO metadata VALUES ('gbrowse_exon_catalog_sha256',?)", (digest,))
    return {"manifest_sha256": digest, "raw_gene_counts": len(source), "dmel_gene_counts": len(values)}
