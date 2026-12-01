-- One row per current, directly associated library. Roles describe the feature's
-- association to this particular library, including experimental-design uses.
select l.uniquename as id, l.name, lt.name as type,
       array(select distinct t.name from library_featureprop p
             join cvterm t on t.cvterm_id = p.type_id
             where p.library_feature_id = lf.library_feature_id order by t.name) as roles
from feature f
join library_feature lf using (feature_id)
join library l on l.library_id = lf.library_id and not l.is_obsolete
join cvterm lt on lt.cvterm_id = l.type_id
where f.uniquename = $1 and not f.is_obsolete
order by l.uniquename, l.library_id
limit $2 offset $3
