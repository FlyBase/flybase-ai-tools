-- $1 FBlc, $2 optional FlyBase ID prefix. Number of current (non-obsolete) features linked to the library, matching what features.sql can list.
select count(*)::bigint as n
from library x join library_feature xf on xf.library_id = x.library_id join feature f on f.feature_id = xf.feature_id and f.is_obsolete = false
where x.uniquename = $1 and not x.is_obsolete
  and ($2::text is null or left(f.uniquename, 4) = $2)
