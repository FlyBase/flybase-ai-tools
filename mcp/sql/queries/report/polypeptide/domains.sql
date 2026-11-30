-- $1 FBpp. The common domain page returns only annotated hits for this protein.
with products as (
  select p.feature_id, p.uniquename as protein_id, null::text as transcript_id, false as keep_domainless
  from feature p where p.uniquename = $1
),
