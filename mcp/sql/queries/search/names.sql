-- $1 raw query, $2 species or null, $3 data_class or null, $4 fetch count, $5 offset, $6 prefix_only,
-- $7 query with LIKE wildcards escaped by backslash.
-- Three or more characters use the GIN trigram index through ilike; two-character queries use the
-- lower(name) text_pattern_ops btree through the prefix branch.
select page.entity_id, page.data_class, page.species, page.matched, page.name_kind, f.name as current_symbol, page.match_kind
from (
  select entity_id, data_class, species, matched, name_kind, match_kind, is_exact, is_prefix, is_current, name_len
  from (
    select distinct on (n.entity_id)
           n.entity_id, n.data_class, n.species, n.name as matched, n.name_kind,
           case when lower(n.name) = lower($1) then 'exact'
                when lower(n.name) like (lower($7) || '%') escape '\' then 'prefix'
                else 'substring' end as match_kind,
           (lower(n.name) = lower($1)) as is_exact,
           (lower(n.name) like (lower($7) || '%') escape '\') as is_prefix,
           n.is_current,
           length(n.name) as name_len
    from mcp.name_index n
    where (($6::bool and lower(n.name) like (lower($7) || '%') escape '\')
           or (not $6::bool and n.name ilike ('%' || $7 || '%') escape '\'))
      and ($2::text is null or n.species = $2)
      and ($3::text is null or n.data_class = $3)
    order by n.entity_id,
             (lower(n.name) = lower($1)) desc,
             (lower(n.name) like (lower($7) || '%') escape '\') desc,
             n.is_current desc, length(n.name), n.name
  ) dedup
  order by is_exact desc, is_prefix desc, is_current desc, name_len, entity_id, matched
  limit $4 offset $5
) page
left join lateral (
  select f.name
  from feature f
  where f.uniquename = page.entity_id
  order by f.is_obsolete, f.is_analysis, f.feature_id
  limit 1
) f on true
order by page.is_exact desc, page.is_prefix desc, page.is_current desc, page.name_len, page.entity_id, page.matched
