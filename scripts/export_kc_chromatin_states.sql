-- Tab-separated fields for build_jbrowse_features.py, with zero-based half-open bounds.
-- Run with psql -XAt -F $'\t' on the Chado database for the desired FlyBase release.
SELECT chromosome.uniquename, loc.fmin, loc.fmax, colors.label, domain.uniquename
FROM library dataset
JOIN library_feature members ON members.library_id = dataset.library_id
JOIN feature domain ON domain.feature_id = members.feature_id
JOIN cvterm kind ON kind.cvterm_id = domain.type_id
JOIN organism species ON species.organism_id = domain.organism_id
JOIN featureloc loc ON loc.feature_id = domain.feature_id
JOIN feature chromosome ON chromosome.feature_id = loc.srcfeature_id
JOIN cvterm reference_kind ON reference_kind.cvterm_id = chromosome.type_id
JOIN library_feature classification ON classification.feature_id = domain.feature_id
JOIN library child ON child.library_id = classification.library_id
JOIN (VALUES ('FBlc0001679','GREEN'), ('FBlc0001680','YELLOW'),
             ('FBlc0001681','RED'), ('FBlc0001682','BLUE'), ('FBlc0001683','BLACK'))
     AS colors(id, label) ON colors.id = child.uniquename
WHERE dataset.uniquename = 'FBlc0000187' AND NOT domain.is_obsolete
  AND kind.name = 'region' AND species.abbreviation = 'Dmel'
  AND reference_kind.name = 'golden_path' AND loc.rank = 0 AND loc.locgroup = 0
ORDER BY chromosome.uniquename COLLATE "C", loc.fmin, loc.fmax, domain.uniquename COLLATE "C";
