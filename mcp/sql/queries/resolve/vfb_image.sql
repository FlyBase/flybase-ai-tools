-- Start from this provider's exact image and its usually one or two linked features.
-- Looking up each feature by primary key avoids scanning every recombinant construct.
with linked_features as materialized (
  select distinct fx.feature_id
  from db join dbxref x on x.db_id = db.db_id
  join feature_dbxref fx on fx.dbxref_id = x.dbxref_id and fx.is_current
  where db.name = 'VFB' and x.url = $1
    and exists (select 1 from dbxrefprop p join cvterm t on t.cvterm_id = p.type_id
                where p.dbxref_id = x.dbxref_id and t.name = 'linkout')
)
select f.uniquename as id, f.name as symbol, o.abbreviation as species
from linked_features l
cross join lateral (
  select f.uniquename, f.name, f.organism_id from feature f
  where f.feature_id = l.feature_id and not f.is_obsolete and f.uniquename ~ '^FBtp[0-9]{7}$'
  limit 1
) f
join organism o on o.organism_id = f.organism_id
where $2::text is null or o.abbreviation = $2
order by id
