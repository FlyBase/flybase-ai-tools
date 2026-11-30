-- Curated relationships point from aberration to gene. Keep explicit negative findings.
with kinds(name, ord) as (
    select * from unnest(array[
        'deletes','molec_deletes','part_deletes','molec_partdeletes','duplicates','molec_dups','part_duplicates','molec_partdups',
        'useful_Df_direct','useful_Df_from_cyto','useful_Dp_from_cyto','nondeletes',
        'molec_nondeletes','nonduplicates','molec_nondups'
    ]) with ordinality
)
select rt.name as relationship, g.uniquename as id, g.name as symbol,
    coalesce(array_agg(distinct p.uniquename::text order by p.uniquename::text)
        filter (where p.uniquename ~ '^FBrf[0-9]+$'), '{}'::text[]) as refs
from feature ab
join feature_relationship fr on fr.subject_id = ab.feature_id
join cvterm rt on rt.cvterm_id = fr.type_id
join kinds on kinds.name = rt.name
join feature g on g.feature_id = fr.object_id and not g.is_obsolete and left(g.uniquename,4) = 'FBgn'
left join feature_relationship_pub rp on rp.feature_relationship_id = fr.feature_relationship_id
left join pub p on p.pub_id = rp.pub_id and not p.is_obsolete
where ab.uniquename = $1
group by kinds.ord, rt.name, g.uniquename, g.name
order by kinds.ord, g.name, g.uniquename
limit $2 offset $3
