-- $1 uniquename, $2 fetch. Stocks from the derived_stock_* properties (insertions, aberrations, balancers, constructs),
-- resolving canonical genotypes from stock/genotype after paging so colons (e.g. :: fusions, Tag:) are not truncated.
with page as (
  select distinct s.fbst as id, s.center as provider, s.stock_number, s.genotype
  from flybase.get_stocks($1) s
  order by s.center, s.stock_number, s.fbst
  limit $2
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
order by p.provider, p.stock_number, p.id
