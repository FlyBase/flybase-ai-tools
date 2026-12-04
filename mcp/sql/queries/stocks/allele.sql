-- $1 FBal, $2 gal4_only, $3 provider or null, $4 fetch, $5 offset. Stocks carrying the allele; gal4_only keeps stocks that
-- also carry a Scer\GAL4 allele (gene.allele_stock joined back by stock).
-- Resolve canonical genotype from stock/genotype after paging so colons (e.g. :: fusions, Tag:) are not truncated.
with page as (
  select distinct on (s.fbst_id) s.fbst_id as id, s.center as provider, s.stock_number, s.genotype
  from gene.allele a join gene.allele_stock s on s.allele_id = a.id
  where a.fbal_id = $1 and ($3::text is null or s.center = $3)
    and (not $2::bool or exists (select 1 from gene.allele_stock s2 join gene.allele a2 on a2.id = s2.allele_id where s2.fbst_id = s.fbst_id and left(a2.symbol, 9) = 'Scer\GAL4'))
  order by s.fbst_id limit $4 offset $5
)
select p.id, p.provider, p.stock_number, coalesce(cg.genotype, p.genotype) as genotype
from page p
left join lateral (
  select coalesce(g.uniquename, st.description) as genotype
  from stock st
  left join stock_genotype sg on sg.stock_id = st.stock_id
  left join genotype g on g.genotype_id = sg.genotype_id
  where st.uniquename = p.id
  order by st.is_obsolete, sg.stock_genotype_id
  limit 1
) cg on true
order by p.id
