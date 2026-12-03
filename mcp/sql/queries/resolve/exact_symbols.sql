-- $1 text[] of exact symbols/names, $2 species or null, $3 data_classes text[] or null.
-- Indexed exact lookup against current entries in mcp.name_index with species and class filters
-- applied before ordering, so neither valid matches nor competing matches are ever dropped by a row cap.
select x.input, n.entity_id, n.data_class, n.species, n.name as matched, n.name_kind, f.name as current_symbol
from unnest($1::text[]) x(input)
join mcp.name_index n on lower(n.name) = lower(x.input) and n.is_current and n.name_kind in ('symbol', 'fullname')
left join feature f on f.uniquename = n.entity_id
where ($2::text is null or n.species = $2 or (n.species is null and n.data_class <> 'gene'))
  and ($3::text[] is null or n.data_class = any($3::text[]))
order by x.input,
  (n.species = 'Dmel') desc,
  (n.name_kind = 'symbol') desc,
  (n.name = x.input) desc,
  (n.data_class = 'gene') desc,
  n.entity_id,
  n.name_kind,
  n.name
