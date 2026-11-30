-- $1 current report owner, $2 fetch, $3 offset. A historical ID may have another prefix.
select x.accession as id
from feature owner
join feature_dbxref link on link.feature_id = owner.feature_id
join dbxref x on x.dbxref_id = link.dbxref_id
join db on db.db_id = x.db_id
where owner.uniquename = $1 and not owner.is_obsolete
  and not link.is_current and lower(db.name) = 'flybase'
group by db.name, x.accession
order by min(link.feature_dbxref_id)
limit $2 offset $3
