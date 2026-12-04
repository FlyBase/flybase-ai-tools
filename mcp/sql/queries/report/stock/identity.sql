select s.uniquename, s.name as stock_number, s.description, coalesce(cg.genotype, s.description) as genotype, st.name as stock_type,
  (select sc.uniquename from stockcollection_stock ss join stockcollection sc on sc.stockcollection_id = ss.stockcollection_id where ss.stock_id = s.stock_id limit 1) as provider
from stock s join cvterm st on st.cvterm_id = s.type_id
left join lateral (
  select g.uniquename as genotype
  from stock_genotype sg join genotype g on g.genotype_id = sg.genotype_id
  where sg.stock_id = s.stock_id
  order by sg.stock_genotype_id
  limit 1
) cg on true
where s.uniquename = $1 and s.is_obsolete = false
