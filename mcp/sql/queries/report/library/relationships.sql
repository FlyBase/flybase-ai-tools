-- $1 FBlc, $2 fetch, $3 offset. Preserve each released edge's subject and object.
select s.uniquename as subject_id, s.name as subject_name, st.name as subject_type,
  rt.name as relationship,
  o.uniquename as object_id, o.name as object_name, ot.name as object_type
from library owner
join library_relationship lr on owner.library_id in (lr.subject_id, lr.object_id)
join library s on s.library_id = lr.subject_id and not s.is_obsolete
join library o on o.library_id = lr.object_id and not o.is_obsolete
join cvterm st on st.cvterm_id = s.type_id
join cvterm ot on ot.cvterm_id = o.type_id
join cvterm rt on rt.cvterm_id = lr.type_id
where owner.uniquename = $1
order by s.uniquename, o.uniquename, rt.name, lr.library_relationship_id
limit $2 offset $3
