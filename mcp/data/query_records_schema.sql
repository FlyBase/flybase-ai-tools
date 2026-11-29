create table metadata(key text primary key, value text not null) without rowid;
create table records(
    id text primary key, data_class text not null, species text,
    symbol text, name text, annotation_symbol text, feature_type text,
    location_arm text, location_min integer, location_max integer, location_strand integer,
    associated_gene text, associated_gene_id text, mutagen text,
    species_member integer not null default 1 check (species_member in (0, 1)),
    check ((data_class = 'reference') = (species is null)),
    check ((data_class in ('reference', 'stock')) = (symbol is null))
) without rowid;
create table website_species(
    name text primary key, has_index integer not null check (has_index in (0, 1))
) without rowid;
create index record_class_species on records(data_class, species, species_member, id);
create index record_symbol on records(data_class, symbol collate nocase);
create index record_associated_gene on records(data_class, associated_gene collate nocase);
create index record_associated_gene_id on records(data_class, associated_gene_id collate nocase);
create table dictionary_catalog(
    data_class text not null, field text not null, available integer not null,
    source_total integer not null, source_sha256 text not null,
    primary key(data_class, field)
) without rowid;
create table dictionary(
    data_class text not null, field text not null, ordinal integer not null,
    value text not null, occurrences integer not null,
    primary key(data_class, field, ordinal)
) without rowid;

create table known_fields(
    data_class text not null, selector text not null,
    primary key(data_class, selector)
) without rowid;
create table field_catalog(
    data_class text not null, selector text not null, label text not null,
    website_field text not null, record_count integer not null,
    primary key(data_class, selector)
) without rowid;
create table named_values(
    record_id text not null, field text not null, value not null,
    primary key(field, record_id)
) without rowid;
