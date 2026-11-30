-- $1 FBgn. Restrict to current transcript/product relationships before fetching their domains.
-- Filter ID prefixes on the linked rows. An index scan over every FBtr or FBpp is expensive here.
with products as (
  select distinct p.feature_id, p.uniquename as protein_id, t.uniquename as transcript_id, true as keep_domainless
  from feature g
  join feature_relationship gt on gt.object_id = g.feature_id
  join cvterm part on part.cvterm_id = gt.type_id and part.name = 'partof'
  join feature t on t.feature_id = gt.subject_id and not t.is_obsolete and left(t.uniquename, 4) = 'FBtr'
  join feature_relationship tp on tp.object_id = t.feature_id
  join cvterm produced on produced.cvterm_id = tp.type_id and produced.name = 'producedby'
  join feature p on p.feature_id = tp.subject_id and not p.is_obsolete and left(p.uniquename, 4) = 'FBpp'
  where g.uniquename = $1
),
