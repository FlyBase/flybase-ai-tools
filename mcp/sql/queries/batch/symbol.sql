select f.uniquename as id, f.name as value, 1::bigint as n from feature f where f.feature_id = any($1::integer[]) and f.is_obsolete = false
