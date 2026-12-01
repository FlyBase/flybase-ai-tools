-- $1 library ID, $2 fetch, $3 offset, $4 optional FlyBase ID prefix.
select f.uniquename as id, f.name as symbol, ft.name as type,
       array(select distinct t.name from library_featureprop p join cvterm t on t.cvterm_id = p.type_id
             where p.library_feature_id = xf.library_feature_id order by t.name) as roles
from library x join library_feature xf on xf.library_id = x.library_id join feature f on f.feature_id = xf.feature_id and f.is_obsolete = false join cvterm ft on ft.cvterm_id = f.type_id
where x.uniquename = $1 and not x.is_obsolete
  and ($4::text is null or left(f.uniquename, 4) = $4)
order by f.uniquename, f.feature_id limit $2 offset $3
