-- Select and page the break_of edges first. Locations are children of the
-- breakpoint and must stay together, including alternate location groups.
select b.uniquename as name, bt.name as type, rel.name as relationship, fr.rank,
       coalesce((select jsonb_agg(jsonb_build_object(
           'source', src.uniquename, 'fmin', fl.fmin, 'fmax', fl.fmax,
           'start', case when fl.fmin = fl.fmax then fl.fmax
                         when fl.fmin < fl.fmax then fl.fmin::bigint + 1 end,
           'end', fl.fmax, 'strand', fl.strand, 'locgroup', fl.locgroup, 'rank', fl.rank,
           'is_fmin_partial', fl.is_fmin_partial, 'is_fmax_partial', fl.is_fmax_partial
       ) order by fl.locgroup, fl.rank, fl.featureloc_id)
       from featureloc fl left join feature src on src.feature_id = fl.srcfeature_id
       where fl.feature_id = b.feature_id), '[]'::jsonb) as locations
from feature owner
join feature_relationship fr on fr.object_id = owner.feature_id
join cvterm rel on rel.cvterm_id = fr.type_id and rel.name = 'break_of'
join feature b on b.feature_id = fr.subject_id and not b.is_obsolete
join cvterm bt on bt.cvterm_id = b.type_id and bt.name = 'chromosome_breakpoint'
where owner.uniquename = $1 and not owner.is_obsolete
order by fr.rank, b.uniquename, fr.feature_relationship_id
limit $2 offset $3
