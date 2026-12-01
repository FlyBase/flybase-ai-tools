select count(*) as total
from feature f join library_feature lf using (feature_id)
join library l on l.library_id = lf.library_id and not l.is_obsolete
where f.uniquename = $1 and not f.is_obsolete
