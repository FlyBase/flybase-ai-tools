-- Distinct directly associated records with the citations on their links.
select m.uniquename as id, m.name,
       coalesce(array_agg(distinct p.uniquename order by p.uniquename)
           filter (where p.uniquename like 'FBrf%'), '{}') as references
from library l
join library_strain r using (library_id)
join strain m on m.strain_id = r.strain_id and not m.is_obsolete
left join pub p on p.pub_id = r.pub_id and not p.is_obsolete
where l.uniquename = $1 and not l.is_obsolete
group by m.strain_id, m.uniquename, m.name
order by m.uniquename, m.strain_id
limit $2 offset $3
