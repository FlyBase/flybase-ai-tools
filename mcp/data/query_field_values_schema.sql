CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE menus(
    dataset TEXT NOT NULL,
    field TEXT NOT NULL,
    choice_count INTEGER NOT NULL CHECK(choice_count > 0),
    source_total INTEGER NOT NULL CHECK(source_total >= choice_count),
    source_sha256 TEXT NOT NULL,
    PRIMARY KEY(dataset, field)
) WITHOUT ROWID;
CREATE TABLE choices(
    dataset TEXT NOT NULL,
    field TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK(ordinal >= 0),
    value TEXT NOT NULL,
    occurrences INTEGER NOT NULL CHECK(occurrences > 0),
    PRIMARY KEY(dataset, field, ordinal),
    FOREIGN KEY(dataset, field) REFERENCES menus(dataset, field)
) WITHOUT ROWID;
