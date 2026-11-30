-- Parameters: root IDs as JSON, traverse children, entity class prefix, page limit and offset.
-- UNION visits a node once across cycles, shared descendants and multiple roots.
with recursive scope(id) as (
    select value from json_each(?1)
    union
    select c.child from scope s join children c on c.parent = s.id where ?2
    limit 40001
), hits as materialized (
    select m.id, m.term from scope s cross join members m
    where m.term = s.id and m.class = ?3
    limit 200001
), grouped as materialized (
    select id, count(*) as matching_terms, min(term) as example_term
    from hits group by id
), totals as (
    select (select count(*) from scope) as nodes,
           (select count(*) from hits) as hits,
           (select count(*) from grouped) as total
), page as (
    select * from grouped order by id limit ?4 offset ?5
)
select nodes, hits, total, page.id, matching_terms, example_term
from totals left join page on true order by page.id
