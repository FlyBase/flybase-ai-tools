-- $1 is the resolved fly gene's physical feature_id, or null for a human symbol/identifier.
select exists (select 1 from mcp.diopt_orthologs) as loaded,
       (select o.abbreviation from feature f join organism o using (organism_id)
        where f.feature_id = $1::integer) as source_species
