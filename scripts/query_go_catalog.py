"""Extend a QueryBuilder catalog with released GO term membership for genes."""

import gzip
import hashlib
from io import BytesIO
import re

GO_ID = re.compile(r"GO:[0-9]{7}")
GENE_ID = re.compile(rb"FBgn[0-9]{7}")
RELATIONSHIPS = {"is_a", "part_of", "regulates"}


def association_rows(path, expected_digest):
    """Read only the unqualified GO IDs in the website's association catalog."""
    term = None
    previous_term = None
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for line in source:
            digest.update(line)
            if line.startswith((b" ", b"\t")):
                if term is not None:
                    for id_ in line.split():
                        if id_.startswith(b"FBgn"):
                            if not GENE_ID.fullmatch(id_):
                                raise ValueError(f"invalid GO gene ID {id_!r}")
                            yield term, id_.decode("ascii")
                continue
            heading = line.strip().decode("ascii", errors="replace")
            term = heading if GO_ID.fullmatch(heading) else None
            if term is not None:
                if previous_term is not None and term <= previous_term:
                    raise ValueError(f"duplicate or out-of-order GO catalog block {term}")
                previous_term = term
    if digest.hexdigest() != expected_digest:
        raise ValueError("QueryBuilder GO association source checksum mismatch")


def hierarchy_rows(path, expected_digest):
    """Yield the relationship types included by the website's GO children index."""
    term = None
    in_term = False
    edges = set()
    compressed = path.read_bytes()
    if hashlib.sha256(compressed).hexdigest() != expected_digest:
        raise ValueError("QueryBuilder GO hierarchy source checksum mismatch")
    with gzip.open(BytesIO(compressed), "rt", encoding="utf-8") as source:
        for line in source:
            if line.startswith("["):
                term = None
                in_term = line.strip() == "[Term]"
            if not in_term:
                continue
            if line.startswith("id: "):
                term = line[4:].strip()
                if not GO_ID.fullmatch(term):
                    raise ValueError(f"invalid GO ontology term {term!r}")
            elif line.startswith("is_a: "):
                parent = line[6:].split()[0]
                if term is None or not GO_ID.fullmatch(parent):
                    raise ValueError("invalid GO is_a relationship")
                edges.add((parent, term))
            elif line.startswith("relationship: "):
                kind, parent, *_ = line[14:].split()
                if kind in RELATIONSHIPS:
                    if term is None or not GO_ID.fullmatch(parent):
                        raise ValueError("invalid GO hierarchy relationship")
                    edges.add((parent, term))
    return sorted(edges)


def build_go_catalog(db, associations, association_digest, hierarchy, hierarchy_digest):
    db.execute("""CREATE TABLE go_genes(
        term TEXT NOT NULL, record_id TEXT NOT NULL, PRIMARY KEY(term, record_id)
    ) WITHOUT ROWID""")
    db.execute("""CREATE TABLE go_children(
        parent TEXT NOT NULL, child TEXT NOT NULL, PRIMARY KEY(parent, child)
    ) WITHOUT ROWID""")
    db.executemany("INSERT INTO go_genes VALUES (?,?)", association_rows(associations, association_digest))
    db.executemany("INSERT INTO go_children VALUES (?,?)", hierarchy_rows(hierarchy, hierarchy_digest))
    pairs, = db.execute("SELECT count(*) FROM go_genes").fetchone()
    edges, = db.execute("SELECT count(*) FROM go_children").fetchone()
    if not pairs or not edges:
        raise ValueError("empty QueryBuilder GO catalog")
    db.execute("CREATE TEMP TABLE go_record_ids(id TEXT PRIMARY KEY) WITHOUT ROWID")
    db.execute("INSERT INTO go_record_ids SELECT DISTINCT record_id FROM go_genes")
    if db.execute("""SELECT g.id FROM go_record_ids g LEFT JOIN records r ON r.id=g.id
                     WHERE r.id IS NULL OR r.data_class!='gene' LIMIT 1""").fetchone():
        raise ValueError("GO catalog contains a gene absent from the QueryBuilder catalog")
    # Native QueryBuilder applies its species index to the final projected IDs.
    # The ordinary catalog stores only the record's nominal species membership.
    # Prove equivalent membership for every indexed GO gene before reusing it.
    extra = db.execute("""SELECT g.id, n.species
        FROM native_species.members n CROSS JOIN go_record_ids g ON g.id=cast(n.id AS TEXT)
        CROSS JOIN records r ON r.id=g.id
        WHERE n.id>=cast('FBgn' AS BLOB) AND n.id<cast('FBgo' AS BLOB)
          AND length(n.value)>0 AND n.value<>x'30'
          AND (r.species_member=0 OR r.species!=n.species)
        LIMIT 1""").fetchone()
    if extra:
        raise ValueError(f"GO gene membership outside its catalog species scope: {extra!r}")
    absent = db.execute("""SELECT g.id, r.species
        FROM go_record_ids g JOIN records r ON r.id=g.id
        WHERE r.species_member=1 AND NOT EXISTS (
            SELECT 1 FROM native_species.members n
            WHERE n.id=cast(g.id AS BLOB) AND n.species=r.species
              AND length(n.value)>0 AND n.value<>x'30'
        ) LIMIT 1""").fetchone()
    if absent:
        raise ValueError(f"GO gene catalog membership absent from native species: {absent!r}")
    db.execute("DROP TABLE go_record_ids")
    metadata = {
        "go_query_schema": "1", "go_gene_pairs": str(pairs), "go_tree_edges": str(edges),
        "go_association_sha256": association_digest, "go_hierarchy_sha256": hierarchy_digest,
    }
    db.executemany("INSERT INTO metadata VALUES (?,?)", metadata.items())
    return metadata
