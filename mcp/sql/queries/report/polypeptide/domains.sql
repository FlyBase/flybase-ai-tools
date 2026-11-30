-- $1 FBpp, $2 fetch, $3 offset. Polypeptide domains located on the polypeptide (0-based fmin), with their InterPro/Pfam/SMART accessions.
-- Per-exon domain parts (`...-exonN`, partof the whole domain, no dbxrefs; present from FB2026_03) are left out.
select d.name, fl.fmin, fl.fmax, metadata.abbrev, metadata.classification,
  (select string_agg(db.name || ':' || x.accession, ' ' order by db.name, x.accession) from feature_dbxref fd join dbxref x on x.dbxref_id = fd.dbxref_id join db on db.db_id = x.db_id where fd.feature_id = d.feature_id) as accessions
from feature p join featureloc fl on fl.srcfeature_id = p.feature_id join feature d on d.feature_id = fl.feature_id and d.is_obsolete = false
join cvterm dt on dt.cvterm_id = d.type_id and dt.name = 'polypeptide_domain'
-- Website labels belong to current domain cross-references. The accession list above also includes historical links.
left join lateral (
  select
    (array_agg(prop.value order by fd.feature_dbxref_id, prop.rank, prop.dbxrefprop_id)
      filter (where term.name = 'domain name abbreviation' and db.name = 'INTERPRO'))[1] as abbrev,
    (array_agg(prop.value order by fd.feature_dbxref_id, prop.rank, prop.dbxrefprop_id)
      filter (where term.name = 'domain classification'))[1] as classification
  from feature_dbxref fd
  join dbxref x on x.dbxref_id = fd.dbxref_id
  join db on db.db_id = x.db_id
  join dbxrefprop prop on prop.dbxref_id = x.dbxref_id
  join cvterm term on term.cvterm_id = prop.type_id
  where fd.feature_id = d.feature_id and fd.is_current
    and term.name in ('domain name abbreviation', 'domain classification')
) metadata on true
where p.uniquename = $1
  and not exists (select 1 from feature_relationship pr join cvterm prt on prt.cvterm_id = pr.type_id and prt.name = 'partof'
    join feature whole on whole.feature_id = pr.object_id and whole.type_id = d.type_id where pr.subject_id = d.feature_id)
order by fl.fmin, fl.fmax, d.name, fl.featureloc_id limit $2 offset $3
