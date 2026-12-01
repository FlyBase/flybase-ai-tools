-- The website assigns categories to allele rows belonging to this gene.
-- An attachment on another row with the same FBal does not belong to this row.
with alleles as materialized (
    select a.*, f.name as gene_symbol
    from feature f join gene.allele a on a.gene_id = f.feature_id
    where f.uniquename = $1 and not f.is_obsolete and a.gene_is_regulatory_region = false and a.is_alleleof
), categories(ord, name) as (values
    (1, 'Loss of function allele'), (2, 'Amorphic allele'), (3, 'Fluorescently-tagged allele'),
    (4, 'UAS RNAi'), (5, 'UAS wild-type cDNA'), (6, 'Untagged genomic rescue'),
    (7, 'Fluorescently-tagged genomic rescue')
), classified as materialized (
    select a.id, a.fbal_id, a.symbol, coalesce(a.paper_count, 0) as paper_count,
           coalesce(a.stocks_count, 0) as stocks_count, coalesce(a.pub_count, 0) as pub_count, category.ord
    from alleles a
    cross join lateral (
        select bool_or(strpos(c.name, 'loss of function') > 0) as loss,
               bool_or(strpos(c.name, 'amorphic') > 0) as amorphic
        from gene.allele_class c where c.allele_id = a.id
    ) classes
    cross join lateral (
        select bool_or(strpos(p.transgenic_product_class, 'RNAi_reagent') > 0) as rnai,
               bool_or(strpos(p.transgenic_product_class, 'wild_type') > 0) as wild_type,
               bool_or(strpos(p.transgenic_product_class, 'genomic_DNA') > 0) as genomic,
               bool_or(strpos(p.transgenic_product_class, 'cDNA') > 0) as cdna
        from gene.allele_transgenic_product_class p where p.allele_id = a.id
    ) product
    cross join lateral (
        select bool_or(t.rel_type = 'has_reg_region' and strpos(t.symbol, 'UAS') > 0) as uas,
               bool_or(t.rel_type = 'has_reg_region' and strpos(t.symbol, a.gene_symbol) > 0) as own_region,
               count(*) filter (where t.rel_type = 'tagged_with') > 0 as tagged,
               bool_or(t.rel_type = 'tagged_with' and exists (
                   select 1 from gene.tool_use u where u.tool_id = t.id and strpos(u.name, 'fluorescent') > 0
               )) as fluorescent
        from (
            select t.id, t.rel_type, t.symbol from gene.tool t where t.allele_id = a.id
            union all
            select t.id, t.rel_type, t.symbol
            from (
                select c.id from gene.construct c where c.allele_id = a.id
                union all
                select c.id from gene.insertion i join gene.construct c on c.insertion_id = i.id
                where i.allele_id = a.id
            ) owned
            join gene.tool t on t.construct_id = owned.id
            where a.propagate_transgenic_uses
        ) t
    ) tools
    cross join lateral (values
        (1, not a.is_construct and classes.loss),
        (2, not a.is_construct and classes.amorphic),
        (3, not a.is_construct and tools.fluorescent),
        (4, a.is_construct and product.rnai and tools.uas),
        (5, a.is_construct and product.cdna and product.wild_type and tools.uas),
        (6, a.is_construct and product.genomic and product.wild_type and tools.own_region and not tools.tagged),
        (7, a.is_construct and product.genomic and product.wild_type and tools.own_region and tools.fluorescent)
    ) category(ord, eligible)
    where category.eligible
), ranked as materialized (
    select c.*, rank() over (partition by ord order by paper_count desc nulls last,
             stocks_count desc nulls last, pub_count desc nulls last) as usage_rank
    from classified c
), summary as (
    select c.ord, c.name, count(r.id) as members, count(r.id) filter (where usage_rank = 1) as top_count
    from categories c left join ranked r using (ord) group by c.ord, c.name
), page as (
    select r.*, c.name from ranked r join categories c using (ord)
    order by r.ord, r.usage_rank, r.fbal_id, r.id limit $2 offset $3
)
select (select jsonb_agg(jsonb_build_object('category', name, 'members', members,
          'top_ranked', top_count) order by ord) from summary) as categories,
       p.name, p.fbal_id, p.symbol, p.paper_count, p.stocks_count, p.pub_count, p.usage_rank
from (values (1)) anchor(n) left join page p on true
order by p.ord, p.usage_rank, p.fbal_id, p.id
