-- Exact GO term, with optional primary gene ID, qualifier and negation filters.
with page as materialized (
    select fc.feature_cvterm_id, f.uniquename as gene_id, f.name as symbol,
           fc.is_not, fc.pub_id
    from feature_cvterm fc
    join feature f on f.feature_id = fc.feature_id
    where fc.cvterm_id = $1
      and not f.is_obsolete
      and left(f.uniquename, 4) = 'FBgn'
      and ($2::text is null or f.uniquename = $2)
      and ($3::text is null or exists (
            select 1
            from feature_cvtermprop qualifier
            join cvterm t on t.cvterm_id = qualifier.type_id
            where qualifier.feature_cvterm_id = fc.feature_cvterm_id
              and qualifier.value is null and t.name = $3
      ))
      and ($4::boolean is null or fc.is_not = $4)
    order by fc.feature_cvterm_id
    limit $5 offset $6
)
select page.*, p.uniquename as publication,
    (select coalesce(jsonb_agg(
        jsonb_build_object('type', t.name, 'value', prop.value, 'rank', prop.rank)
        order by prop.rank, prop.feature_cvtermprop_id
    ), '[]'::jsonb)
     from feature_cvtermprop prop
     join cvterm t on t.cvterm_id = prop.type_id
     where prop.feature_cvterm_id = page.feature_cvterm_id
    ) as properties,
    (select coalesce(jsonb_agg(
        db.name || ':' || x.accession order by db.name, x.accession
    ), '[]'::jsonb)
     from feature_cvterm_dbxref crossref
     join dbxref x on x.dbxref_id = crossref.dbxref_id
     join db on db.db_id = x.db_id
     where crossref.feature_cvterm_id = page.feature_cvterm_id
    ) as cross_references
from page join pub p on p.pub_id = page.pub_id
order by page.feature_cvterm_id
