-- The namespaced DOI links in Chado include obsolete publications. Keep them
-- available alongside current records and collapse equivalent source spellings.
create materialized view if not exists mcp.reference_doi as
select lower(x.accession) as normalized_doi, p.uniquename as id, p.is_obsolete,
       min(x.accession) as doi
from public.db
join public.dbxref x using (db_id)
join public.pub_dbxref link using (dbxref_id)
join public.pub p using (pub_id)
where lower(db.name) = 'doi' and link.is_current and p.uniquename ~ '^FBrf[0-9]{7}$'
group by lower(x.accession), p.uniquename, p.is_obsolete
with no data;

refresh materialized view mcp.reference_doi;
create unique index if not exists reference_doi_lookup on mcp.reference_doi (normalized_doi, id);
analyze mcp.reference_doi;
do $$ begin
    if exists (select 1 from pg_roles where rolname = 'flybase_mcp') then
        grant select on mcp.reference_doi to flybase_mcp;
    end if;
end $$;
