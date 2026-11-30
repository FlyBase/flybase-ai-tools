-- $1 FBsf, $2 fetch (limit + 1), $3 offset. One sample per position in the embryonic TSS peak.
with profile as (
    select split_part(p.value, ':', 1) as strand,
           string_to_array(split_part(p.value, ':', 2), ',') as probabilities,
           n.value::numeric as read_count
    from feature f
    join featureprop p on p.feature_id = f.feature_id and p.rank = 0
    join cvterm pt on pt.cvterm_id = p.type_id and pt.name = 'probability_distribution'
    join cv on cv.cv_id = pt.cv_id and cv.name = 'property type'
    join featureprop n on n.feature_id = f.feature_id and n.rank = 0
    join cvterm nt on nt.cvterm_id = n.type_id and nt.cv_id = cv.cv_id and nt.name = 'TSS_Read_Count'
    where f.uniquename = $1 and not f.is_obsolete
      and p.value is not null and n.value is not null
      and exists (
          select 1 from library_feature lf join library l using (library_id)
          where lf.feature_id = f.feature_id and l.uniquename = 'FBlc0000202'
      )
)
select strand, read_count::double precision, cardinality(probabilities) as positions,
       i - 1 as profile_offset,
       probabilities[i]::double precision as probability,
       round(read_count * probabilities[i]::numeric)::bigint as estimated_reads
from profile
left join lateral generate_series($3::bigint + 1,
          least(cardinality(probabilities)::bigint, $3::bigint + $2::bigint)) as bases(i) on true
order by i
