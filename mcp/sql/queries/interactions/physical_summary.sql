-- $1 FBgn, $2 fetch (limit + 1 partners), $3 offset (partner offset).
-- Physical interactions grouped by current partner gene in SQL before paging so assay counts,
-- distinct interaction types, references, and offset/next_offset are exact.
with xp as (
  select s.feature_id from feature g join feature_relationship fr on fr.object_id = g.feature_id
  join cvterm rt on rt.cvterm_id = fr.type_id and rt.name = 'associated_with'
  join feature s on s.feature_id = fr.subject_id join cvterm st on st.cvterm_id = s.type_id and st.name = 'polypeptide'
  where g.uniquename = $1 and s.name like '%-XP'
),
pairs as (
  select fi.interaction_id, fo.feature_id as other_id
  from xp join feature_interaction fi on fi.feature_id = xp.feature_id
  join feature_interaction fo on fo.interaction_id = fi.interaction_id and fo.feature_id <> xp.feature_id
  union
  select fi.interaction_id, xp.feature_id
  from xp join feature_interaction fi on fi.feature_id = xp.feature_id
  where not exists (select 1 from feature_interaction f2 where f2.interaction_id = fi.interaction_id and f2.feature_id <> xp.feature_id)
),
hits as (
  select distinct pairs.interaction_id, pg.feature_id as partner_fid
  from pairs join feature_relationship pr on pr.subject_id = pairs.other_id
  join cvterm prt on prt.cvterm_id = pr.type_id and prt.name = 'associated_with'
  join feature pg on pg.feature_id = pr.object_id and left(pg.uniquename, 4) = 'FBgn' and pg.is_obsolete = false
),
grouped as (
  select pg.feature_id as partner_fid, pg.uniquename as partner_id, pg.name as partner_symbol,
    count(distinct i.interaction_id)::bigint as assays,
    array_agg(distinct it.name order by it.name) as types,
    array_agg(distinct i.interaction_id) as iids
  from hits join interaction i on i.interaction_id = hits.interaction_id and i.is_obsolete = false
  join cvterm it on it.cvterm_id = i.type_id
  join feature pg on pg.feature_id = hits.partner_fid
  group by pg.feature_id, pg.uniquename, pg.name
  order by pg.name, pg.feature_id
  limit $2 offset $3
)
select g.partner_id, g.partner_symbol, g.assays, g.types,
  coalesce(
    (select array_agg(distinct p.uniquename order by p.uniquename)
     from interaction_pub ip join pub p on p.pub_id = ip.pub_id
     where ip.interaction_id = any(g.iids)),
    '{}'::text[]
  ) as refs
from grouped g
order by g.partner_symbol, g.partner_fid
