-- Cytological mapping properties and their own publication associations for the returned native rows.
select f.uniquename as id, t.name as property, p.value,
  array(select distinct r.uniquename
        from featureprop_pub fp join pub r on r.pub_id = fp.pub_id
        where fp.featureprop_id = p.featureprop_id and r.uniquename ~ '^FBrf[0-9]{7}$'
        order by r.uniquename) as references
from feature f join featureprop p on p.feature_id = f.feature_id join cvterm t on t.cvterm_id = p.type_id
where f.uniquename = any($1::text[]) and t.name in (
  'curated_cytological_location', 'derived_computed_cyto', 'derived_attributed_breakpoint',
  'derived_computed_breakpoint', 'deleted_segment', 'duplicated_segment', 'cyto_loc_comment'
)
order by f.uniquename, t.name, p.rank, p.featureprop_id
