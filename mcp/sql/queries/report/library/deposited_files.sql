-- $1 FBlc, $2 fetch, $3 offset. Files are properties of this owner only.
-- FlyBase's deposited-file format uses a line per file and semicolon-separated named fields.
select btrim((fields.path)[1], E' \t\r') as url,
  nullif(btrim((fields.kind)[1], E' \t\r'), '') as file_type,
  nullif(btrim((fields.size)[1], E' \t\r'), '') as file_size,
  nullif(btrim((fields.description)[1], E' \t\r'), '') as description,
  array(
    select distinct p.uniquename
    from libraryprop_pub lpp join pub p using (pub_id)
    where lpp.libraryprop_id = lp.libraryprop_id and not p.is_obsolete
    order by p.uniquename
  ) as reference_ids
from library l
join libraryprop lp using (library_id)
join cvterm t on t.cvterm_id = lp.type_id
cross join lateral regexp_split_to_table(lp.value, E'\\n') with ordinality as lines(line, ord)
cross join lateral (
  select regexp_match(lines.line, '(?:^|;)[[:blank:]]*File path:[[:blank:]]*([^;]+)', 'i') as path,
    regexp_match(lines.line, '(?:^|;)[[:blank:]]*File type:[[:blank:]]*([^;]*)', 'i') as kind,
    regexp_match(lines.line, '(?:^|;)[[:blank:]]*File size:[[:blank:]]*([^;]*)', 'i') as size,
    regexp_match(lines.line, '(?:^|;)[[:blank:]]*File description:[[:blank:]]*([^;]*)', 'i') as description
) fields
where l.uniquename = $1 and not l.is_obsolete and t.name = 'deposited_files'
  and btrim((fields.path)[1], E' \t\r') <> ''
order by lp.rank, lp.libraryprop_id, lines.ord
limit $2 offset $3
