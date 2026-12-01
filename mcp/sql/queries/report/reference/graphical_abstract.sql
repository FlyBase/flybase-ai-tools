select pp.value
from pub p
join pubprop pp using (pub_id)
join cvterm t on t.cvterm_id = pp.type_id
where p.uniquename = $1 and not p.is_obsolete
  and t.name = 'graphical_abstract' and btrim(pp.value) <> ''
order by pp.rank, pp.pubprop_id
