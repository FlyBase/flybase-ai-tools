-- In Chado the provider ID is stored in url and the human-readable label in accession.
select distinct x.url as provider_id, x.accession as label
from feature f
join feature_dbxref fx on fx.feature_id = f.feature_id and fx.is_current
join dbxref x on x.dbxref_id = fx.dbxref_id
join db on db.db_id = x.db_id and db.name = 'VFB'
where f.uniquename = $1 and not f.is_obsolete and x.url ~ '^VFB_[0-9a-z]{8}$'
  and exists (select 1 from dbxrefprop p join cvterm t on t.cvterm_id = p.type_id
              where p.dbxref_id = x.dbxref_id and t.name = 'linkout')
order by provider_id, label limit $2 offset $3
