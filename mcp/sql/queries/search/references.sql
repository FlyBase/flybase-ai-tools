-- $1 escaped literal text or null, $2 escaped author surname or null, $3 year text or null,
-- $4 fetch count, $5 offset, $6 last reference ID (compact page) or null, $7 IDs only,
-- $8 only references with a graphical abstract.
select p.uniquename,
       case when not $7::boolean then p.title end as title,
       case when not $7::boolean then p.pyear end as pyear,
       case when not $7::boolean then p.miniref end as miniref,
       case when not $7::boolean then
           (select string_agg(a.surname, ', ' order by a.rank) from pubauthor a where a.pub_id = p.pub_id)
       end as authors
from pub p
left join pub anchor on anchor.uniquename = $6
where p.is_obsolete = false
  and (not $7::boolean or p.uniquename ~ '^FBrf[0-9]{7}$')
  and ($1::text is null or p.title ilike ('%' || $1 || '%') escape '\'
       or p.miniref ilike ('%' || $1 || '%') escape '\')
  and ($2::text is null or exists (select 1 from pubauthor a where a.pub_id = p.pub_id and a.surname ilike $2 escape '\'))
  and ($3::text is null or p.pyear = $3)
  and (not $8::boolean or exists (
      select 1 from pubprop pp join cvterm t on t.cvterm_id = pp.type_id
      where pp.pub_id = p.pub_id and t.name = 'graphical_abstract' and btrim(pp.value) <> ''
  ))
  and ($6::text is null or anchor.pub_id is not null and (
      p.pyear collate "C" < anchor.pyear
      or (p.pyear is null and anchor.pyear is not null)
      or (p.pyear is not distinct from anchor.pyear and p.uniquename collate "C" > anchor.uniquename)
  ))
order by p.pyear collate "C" desc nulls last, p.uniquename collate "C"
limit $4 offset $5
