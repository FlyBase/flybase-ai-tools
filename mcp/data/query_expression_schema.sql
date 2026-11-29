CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE terms(
    position INTEGER NOT NULL CHECK(position BETWEEN 1 AND 7),
    accession TEXT NOT NULL, statement INTEGER NOT NULL,
    PRIMARY KEY(position, accession, statement)
) WITHOUT ROWID;
CREATE TABLE hits(
    statement INTEGER NOT NULL, id TEXT NOT NULL,
    PRIMARY KEY(statement, id)
) WITHOUT ROWID;
CREATE INDEX expression_hit_ids ON hits(id, statement);
CREATE TABLE record_ids(id TEXT PRIMARY KEY, data_class TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE membership(species TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY(species, id)) WITHOUT ROWID;
