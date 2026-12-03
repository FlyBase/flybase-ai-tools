-- $1 FBgn, $2 fetch (limit + 1 partners), $3 offset (partner offset).
-- Genetic interactions grouped by current partner gene in SQL before paging so record counts,
-- directions, references, and offset/next_offset are exact.
with raw as (
  select fr.feature_relationship_id, t.uniquename as partner_id, t.name as partner_symbol, 'subject'::text as direction
  from feature g join feature_relationship fr on fr.subject_id = g.feature_id join cvterm rt on rt.cvterm_id = fr.type_id and rt.name = 'interacts_genetically'
  join feature t on t.feature_id = fr.object_id and t.is_obsolete = false where g.uniquename = $1
  union all
  select fr.feature_relationship_id, s.uniquename as partner_id, s.name as partner_symbol, 'object'::text as direction
  from feature g join feature_relationship fr on fr.object_id = g.feature_id join cvterm rt on rt.cvterm_id = fr.type_id and rt.name = 'interacts_genetically'
  join feature s on s.feature_id = fr.subject_id and s.is_obsolete = false where g.uniquename = $1
),
grouped as (
  select partner_id, partner_symbol,
    count(distinct feature_relationship_id)::bigint as records,
    array_agg(distinct direction order by direction) as directions,
    array_agg(feature_relationship_id) as fr_ids
  from raw
  group by partner_id, partner_symbol
  order by partner_symbol, partner_id
  limit $2 offset $3
)
select g.partner_id, g.partner_symbol, g.records, g.directions,
  coalesce(
    (select array_agg(distinct pb.uniquename order by pb.uniquename)
     from feature_relationship_pub rp join pub pb on pb.pub_id = rp.pub_id
     where rp.feature_relationship_id = any(g.fr_ids)),
    '{}'::text[]
  ) as refs
from grouped g
order by g.partner_symbol, g.partner_id
