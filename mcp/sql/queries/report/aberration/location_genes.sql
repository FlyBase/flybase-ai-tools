-- Release-computed memberships point from gene to aberration.
select distinct g.uniquename as id, g.name as symbol
from feature ab
join feature_relationship fr on fr.object_id = ab.feature_id
join cvterm t on t.cvterm_id = fr.type_id and t.name = 'derived_computed_affected_gene'
join feature g on g.feature_id = fr.subject_id and not g.is_obsolete and left(g.uniquename,4) = 'FBgn'
where ab.uniquename = $1
order by g.name, g.uniquename
limit $2 offset $3
