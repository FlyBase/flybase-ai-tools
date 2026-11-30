-- $1 text[] of FlyBase IDs. One row per (input, status) match: current, secondary (replaced by uniquename), or obsolete.
-- This is the logic of flybase.update_ids inlined (so it also works on public chado) plus an obsolete check, batched.
with inputs as (select distinct unnest($1::text[]) as input),
secondary_targets as (
  -- Deduplicate projections of the same replacement, but keep different IDs for a split.
  select distinct d.accession as input, f.uniquename
  from dbxref d join db on db.db_id = d.db_id and lower(db.name) = 'flybase'
  join feature_dbxref fd on fd.dbxref_id = d.dbxref_id and fd.is_current = false
  join feature f on f.feature_id = fd.feature_id and f.is_obsolete = false
  where d.accession = any($1::text[]) and left(f.uniquename, 4) = left(d.accession, 4)
),
feature_candidates as (
  select uniquename, name, is_obsolete, feature_id, organism_id, is_analysis
  from feature where uniquename = any($1::text[])
  union all
  select f.uniquename, f.name, f.is_obsolete, f.feature_id, f.organism_id, f.is_analysis
  from (select distinct uniquename from secondary_targets) s
  join feature f using (uniquename)
  where not f.is_obsolete
),
feature_ids as (
  -- A computational projection can share a public ID with a biological record.
  -- Use the same owner for exact IDs and secondary targets.
  select distinct on (f.uniquename, f.is_obsolete) f.uniquename, f.name, f.is_obsolete, f.feature_id
  from feature_candidates f join organism o using (organism_id)
  order by f.uniquename, f.is_obsolete, (o.genus = 'Computational') asc nulls last,
           f.is_analysis asc nulls last, f.feature_id
),
cur as (
  select uniquename, name, is_obsolete, feature_id from feature_ids
  union all select uniquename, name, is_obsolete, null from stock where uniquename = any($1::text[])
  union all select uniquename, name, is_obsolete, null from grp where uniquename = any($1::text[])
  union all select uniquename, name, is_obsolete, null from humanhealth where uniquename = any($1::text[])
  union all select uniquename, name, is_obsolete, null from cell_line where uniquename = any($1::text[])
  union all select uniquename, name, is_obsolete, null from library where uniquename = any($1::text[])
  union all select uniquename, name, is_obsolete, null from strain where uniquename = any($1::text[])
  union all select uniquename, null, is_obsolete, null from interaction_group where uniquename = any($1::text[])
  union all select uniquename, null, is_obsolete, null from pub where uniquename = any($1::text[])
)
select i.input, 'current' as status, c.uniquename, c.name, c.feature_id
from inputs i join cur c on c.uniquename = i.input and c.is_obsolete = false
union all select s.input, 'secondary', f.uniquename, f.name, f.feature_id
from secondary_targets s join feature_ids f using (uniquename)
where not f.is_obsolete
union all select i.input, 'obsolete', c.uniquename, c.name, c.feature_id
from inputs i join cur c on c.uniquename = i.input and c.is_obsolete = true
order by 1, 2, 3
