CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE dictionaries(
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    raw BLOB NOT NULL,
    offset_count INTEGER NOT NULL
);
CREATE TABLE offsets(
    dictionary_id INTEGER NOT NULL,
    key BLOB NOT NULL,
    value BLOB NOT NULL,
    PRIMARY KEY(dictionary_id, key),
    FOREIGN KEY(dictionary_id) REFERENCES dictionaries(id)
) WITHOUT ROWID;
