select p.value as score
from feature f
join library_feature lf on lf.feature_id = f.feature_id
join library l on l.library_id = lf.library_id
join library_featureprop p on p.library_feature_id = lf.library_feature_id
join cvterm t on t.cvterm_id = p.type_id
join cv on cv.cv_id = t.cv_id
where f.uniquename = $1
  and f.is_obsolete = false
  and l.uniquename = 'FBlc0006183'
  and cv.name = 'library_featureprop type'
  and t.name = 'testis_specificity_index_score'
limit 2
