-- $1 FBgg, $2 fetch, $3 offset. Group and cite each distinct direct or inherited role separately.
with members as (
  select f.uniquename as id, f.name as symbol, mt.name as membership,
    nullif(coalesce(label.value, pm.group_member_label), '') as label, pm.pathway_pubs,
    array_agg(distinct fg.feature_grpmember_id) as membership_ids
  from grp g
  join grpmember gm using (grp_id)
  join cvterm mt on mt.cvterm_id = gm.type_id
  join feature_grpmember fg using (grpmember_id)
  join feature f on f.feature_id = fg.feature_id and not f.is_obsolete
  left join (
    select gp.grpmember_id, gp.value
    from grpmemberprop gp join cvterm pt on pt.cvterm_id = gp.type_id
    where pt.name = 'derived_grpmember_label'
  ) label using (grpmember_id)
  left join gene_group.pathway_member pm
    on pm.fbgg_id = g.uniquename and pm.fbgn_id = f.uniquename
    and (pm.group_member_label = label.value or (
      label.value is null
      and (nullif(pm.group_member_label, '') is null or mt.name = 'derived_grpmember_feature')
    ))
  where g.uniquename = $1
  group by f.uniquename, f.name, mt.name, nullif(coalesce(label.value, pm.group_member_label), ''), pm.pathway_pubs
  order by membership, symbol, id, label
  limit $2 offset $3
)
select id, symbol, membership, label, substring(label from '^@(FBgg[0-9]{7}):') as subgroup_id,
  array(
    select p.uniquename
    from feature_grpmember_pub gp join pub p using (pub_id)
    where gp.feature_grpmember_id = any(members.membership_ids) and not p.is_obsolete
    union
    select jsonb_array_elements_text(members.pathway_pubs)
    order by 1
  ) as reference_ids
from members
order by membership, symbol, id, label
