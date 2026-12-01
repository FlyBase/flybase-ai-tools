-- The two coordinate rows describe the same comparative feature and location group.
-- Select by source organism so a reverse lookup uses the release's same pair.
with blocks as materialized (
    select f.feature_id, f.uniquename
    from feature f
    where f.type_id in (select cvterm_id from cvterm where name = 'syntenic_region')
      and not f.is_obsolete and ($3::text is null or f.uniquename = $3)
), locations as materialized (
    select b.feature_id, b.uniquename, fl.featureloc_id, fl.fmin, fl.fmax,
           fl.strand, fl.locgroup, fl.rank, src.uniquename as landmark, o.abbreviation
    from blocks b
    join featureloc fl using (feature_id)
    join feature src on src.feature_id = fl.srcfeature_id and not src.is_obsolete
    join cvterm st on st.cvterm_id = src.type_id and st.name = 'golden_path'
    join organism o on o.organism_id = src.organism_id
    where fl.fmin is not null and fl.fmax is not null
)
select a.uniquename as block, a.locgroup, a.landmark as source_landmark,
       a.fmin as source_min, a.fmax as source_max, a.strand as source_strand,
       z.landmark as target_landmark, z.fmin as target_min, z.fmax as target_max,
       z.strand as target_strand
from locations a
join locations z using (feature_id, locgroup)
where a.abbreviation = $1 and z.abbreviation = $2
  and ($4::text is null or (a.landmark = $4 and a.fmin < $6 and a.fmax > $5))
order by a.uniquename collate "C", a.feature_id, a.locgroup, a.rank, z.rank,
         a.featureloc_id, z.featureloc_id
limit $7 offset $8
