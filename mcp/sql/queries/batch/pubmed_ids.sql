select f.uniquename as id, array_to_string((array_agg(distinct d.accession order by d.accession))[1:50], '|') as value, count(distinct d.accession) as n
from feature f cross join lateral mcp.feature_publications(f.feature_id, f.uniquename like 'FBgn%') refs join pub p on p.pub_id = refs.pub_id
join pub_dbxref pd on pd.pub_id = p.pub_id join dbxref d on d.dbxref_id = pd.dbxref_id join db on db.db_id = d.db_id and lower(db.name) = 'pubmed'
where f.feature_id = any($1::integer[]) and f.is_obsolete = false group by f.uniquename
