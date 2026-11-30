-- Shared continuation of the owning report query. $2 fetch, $3 offset.
hits as (
  select p.transcript_id, p.protein_id, loc.*
  from products p
  left join lateral (
    select d.feature_id as domain_id, d.name, fl.fmin, fl.fmax, fl.featureloc_id
    from featureloc fl
    join feature d on d.feature_id = fl.feature_id and not d.is_obsolete
    join cvterm dt on dt.cvterm_id = d.type_id and dt.name = 'polypeptide_domain'
    where fl.srcfeature_id = p.feature_id
      -- Exclude exon fragments whose parent is itself a polypeptide domain.
      and not exists (
        select 1 from feature_relationship sub
        join cvterm rel on rel.cvterm_id = sub.type_id and rel.name = 'partof'
        join feature whole on whole.feature_id = sub.object_id and whole.type_id = d.type_id
        where sub.subject_id = d.feature_id
      )
  ) loc on true
  where loc.domain_id is not null or p.keep_domainless
  order by p.transcript_id, p.protein_id, loc.fmin, loc.fmax, loc.name, loc.featureloc_id
  limit $2 offset $3
)
select h.*, metadata.abbrev, metadata.classification,
  (select string_agg(db.name || ':' || x.accession, ' ' order by db.name, x.accession)
   from feature_dbxref fd join dbxref x on x.dbxref_id = fd.dbxref_id
   join db on db.db_id = x.db_id where fd.feature_id = h.domain_id) as accessions
from hits h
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
  where fd.feature_id = h.domain_id and fd.is_current
    and term.name in ('domain name abbreviation', 'domain classification')
) metadata on true
order by h.transcript_id, h.protein_id, h.fmin, h.fmax, h.name, h.featureloc_id
