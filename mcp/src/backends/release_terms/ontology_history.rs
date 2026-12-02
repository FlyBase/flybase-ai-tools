//! Authoritative identifier history from the ontology files bundled with a website release.
mod references;

use anyhow::ensure;
use references::TermReferences;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
pub struct OntologyHistory {
    sources: HashMap<String, String>,
    term_counts: HashMap<String, usize>,
    terms: HashMap<String, TermHistory>,
    #[serde(default)]
    external_references: bool,
    #[serde(skip)]
    aliases: HashMap<String, Vec<String>>,
}

#[derive(Deserialize, Serialize)]
pub struct TermHistory {
    #[serde(default)]
    is_obsolete: bool,
    #[serde(default, rename(deserialize = "alt_id"))]
    alternate_ids: Vec<String>,
    #[serde(default)]
    replaced_by: Vec<String>,
    #[serde(default)]
    consider: Vec<String>,
    #[serde(default, skip_serializing)]
    references: TermReferences,
}

impl TermHistory {
    pub fn report_metadata(&self, source_url: &str) -> serde_json::Value {
        let mut metadata = serde_json::to_value(self).expect("serializable ontology history");
        if !self.consider.is_empty() {
            metadata["consider_guidance"] = serde_json::json!(
                "Unranked suggestions. Check the annotation evidence before choosing a term. Explicit replacements are listed in replaced_by."
            );
        }
        metadata["source_url"] = serde_json::json!(source_url);
        metadata
    }
}

impl OntologyHistory {
    pub fn validate(&mut self) -> anyhow::Result<()> {
        let mut counts = HashMap::new();
        for (id, term) in &mut self.terms {
            let (prefix, _) = id.split_once(':').unwrap_or_default();
            ensure!(valid_identifier(id), "invalid ontology history term {id}");
            *counts.entry(prefix.to_owned()).or_insert(0) += 1;
            ensure!(
                term.is_obsolete || (term.replaced_by.is_empty() && term.consider.is_empty()),
                "active ontology term {id} has obsoletion guidance"
            );
            for ids in [
                &mut term.alternate_ids,
                &mut term.replaced_by,
                &mut term.consider,
            ] {
                let mut seen = HashSet::new();
                for referenced in ids.iter() {
                    ensure!(
                        referenced != id && valid_identifier(referenced) && seen.insert(referenced),
                        "invalid ontology history reference {referenced} on {id}"
                    );
                }
                ids.sort();
            }
            for alias in &term.alternate_ids {
                self.aliases
                    .entry(alias.clone())
                    .or_default()
                    .push(id.clone());
            }
        }
        let expected = [
            "CHEBI", "DOID", "FBbi", "FBbt", "FBcv", "FBdv", "FBsv", "GO", "MI", "SO",
        ];
        ensure!(
            counts == self.term_counts
                && self.sources.len() == expected.len()
                && expected.iter().all(|prefix| counts.contains_key(*prefix)
                    && self.sources.get(*prefix).is_some_and(|file| {
                        file.ends_with(".obo.gz")
                            && file
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    })),
            "incomplete ontology history sources"
        );
        for owners in self.aliases.values_mut() {
            owners.sort();
        }
        Ok(())
    }

    /// An exact published primary stanza has priority, including obsolete terms.
    pub fn alternates(&self, id: &str) -> &[String] {
        if self.terms.contains_key(id) {
            return &[];
        }
        self.aliases.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    pub fn external_references(&self, id: &str, source_url: &str) -> Option<serde_json::Value> {
        self.external_references
            .then(|| self.terms.get(id))
            .flatten()
            .map(|term| term.references.to_json(id, source_url))
    }

    pub fn get(&self, id: &str) -> Option<(&TermHistory, &str)> {
        let (prefix, _) = id.split_once(':')?;
        Some((self.terms.get(id)?, self.sources.get(prefix)?.as_str()))
    }
}

fn valid_identifier(id: &str) -> bool {
    id.split_once(':').is_some_and(|(prefix, accession)| {
        !prefix.is_empty()
            && prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            && !accession.is_empty()
            && accession
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn exact_obsolete_primary_wins_over_alternate_claims() {
        let mut value = json!({
            "DOID:0111612": {"is_obsolete": true, "consider": ["DOID:0081433", "DOID:0080786"]},
            "DOID:0080786": {"alt_id": ["DOID:0111612", "DOID:123", "DOID:456"]},
            "DOID:0081433": {"alt_id": ["DOID:0111612", "DOID:123"]},
        });
        let prefixes = [
            "CHEBI", "DOID", "FBbi", "FBbt", "FBcv", "FBdv", "FBsv", "GO", "MI", "SO",
        ];
        let mut sources = serde_json::Map::new();
        let mut counts = serde_json::Map::new();
        for prefix in prefixes {
            sources.insert(prefix.into(), json!(format!("{prefix}.obo.gz")));
            counts.insert(prefix.into(), json!(if prefix == "DOID" { 3 } else { 1 }));
            if prefix != "DOID" {
                value[format!("{prefix}:0000001")] = json!({});
            }
        }
        let mut index: OntologyHistory = serde_json::from_value(json!({
            "sources": sources, "term_counts": counts, "terms": value
        }))
        .unwrap();
        index.validate().unwrap();
        assert!(index.alternates("DOID:0111612").is_empty());
        assert_eq!(
            index.alternates("DOID:123"),
            ["DOID:0080786", "DOID:0081433"]
        );
        assert_eq!(index.alternates("DOID:456"), ["DOID:0080786"]);
        let (history, source) = index.get("DOID:0111612").unwrap();
        assert_eq!(source, "DOID.obo.gz");
        let active = index.get("DOID:0080786").unwrap().0.report_metadata(source);
        assert!(active.get("consider_guidance").is_none());
        let value: Value = history.report_metadata(source);
        assert!(
            value["consider_guidance"]
                .as_str()
                .unwrap()
                .contains("Unranked")
        );
        assert_eq!(value["source_url"], source);
        assert_eq!(value["is_obsolete"], true);
        assert_eq!(value["replaced_by"], json!([]));
        assert_eq!(value["consider"], json!(["DOID:0080786", "DOID:0081433"]));
    }
}
