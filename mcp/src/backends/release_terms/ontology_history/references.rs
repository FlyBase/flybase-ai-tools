use crate::output::{cv_term_link, report_link};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default, Deserialize)]
pub(super) struct TermReferences {
    #[serde(default)]
    xrefs: Vec<Reference>,
    #[serde(default)]
    definition_references: Vec<Reference>,
    #[serde(default)]
    synonym_references: Vec<SynonymReferences>,
}

#[derive(Deserialize)]
struct Reference {
    id: String,
    annotation: Option<String>,
}

#[derive(Deserialize)]
struct SynonymReferences {
    synonym: String,
    references: Vec<Reference>,
}

impl TermReferences {
    pub(super) fn to_json(&self, term: &str, source_url: &str) -> Value {
        json!({
            "source_url": source_url,
            "xrefs": self.xrefs.iter().map(Reference::to_json).collect::<Vec<_>>(),
            "definition_references": self.definition_references.iter().map(Reference::to_json).collect::<Vec<_>>(),
            "synonym_references": self.synonym_references.iter().map(|row| json!({
                "synonym": row.synonym,
                "references": row.references.iter().map(Reference::to_json).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "term_viewers": term_viewers(term)
        })
    }
}

impl Reference {
    fn to_json(&self) -> Value {
        let mut value = json!({"id": self.id});
        if let Some(annotation) = &self.annotation {
            value["annotation"] = json!(annotation);
        }
        if let Some(url) = reference_url(&self.id) {
            value["url"] = json!(url);
        }
        value
    }
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

fn reference_url(id: &str) -> Option<String> {
    let direct = id.strip_prefix("url:").unwrap_or(id);
    if let Ok(url) = url::Url::parse(direct)
        && matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
    {
        return Some(direct.to_owned());
    }
    let (prefix, accession) = id.split_once(':')?;
    match prefix {
        "PMID" if digits(accession) => {
            Some(format!("https://pubmed.ncbi.nlm.nih.gov/{accession}/"))
        }
        "MIM" | "OMIM" if digits(accession) => Some(format!("https://omim.org/entry/{accession}")),
        "FlyBase" | "FB" if accession.strip_prefix("FBrf").is_some_and(digits) => {
            Some(report_link(accession))
        }
        "VFB" if accession.strip_prefix("FBbt_").is_some_and(digits) => Some(format!(
            "https://www.virtualflybrain.org/reports/{accession}"
        )),
        "Reactome"
            if accession.starts_with("R-")
                && accession
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            Some(format!("https://reactome.org/content/detail/{accession}"))
        }
        "UBERON" if digits(accession) => Some(format!(
            "https://purl.obolibrary.org/obo/UBERON_{accession}"
        )),
        _ => crate::report::cvterm::canonical_term_id(id).map(|term| cv_term_link(&term)),
    }
}

fn term_viewers(id: &str) -> Vec<Value> {
    let prefix = id.split_once(':').map(|(prefix, _)| prefix);
    let viewers: &[(&str, &str)] = match prefix {
        Some("GO") => &[
            ("QuickGO", "https://www.ebi.ac.uk/QuickGO/term/"),
            ("AmiGO", "https://amigo.geneontology.org/amigo/term/"),
        ],
        Some("DOID") => &[
            ("Disease Ontology", "https://disease-ontology.org/?id="),
            (
                "Alliance of Genome Resources",
                "https://www.alliancegenome.org/disease/",
            ),
        ],
        Some("SO") => &[(
            "Sequence Ontology",
            "https://www.sequenceontology.org/browser/current_release/term/",
        )],
        Some("CHEBI") => &[("ChEBI", "https://www.ebi.ac.uk/chebi/searchId.do?chebiId=")],
        _ => &[],
    };
    viewers
        .iter()
        .map(|(name, base)| json!({"name": name, "url": format!("{base}{id}"), "source": "flybase_term_report"}))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ontology_references_and_viewer_provenance_have_distinct_roles() {
        let refs: TermReferences = serde_json::from_value(json!({
            "xrefs": [{"id": "MIM:263000"}, {"id": "MIM:PS267700"}],
            "definition_references": [{"id": "url:http://example.org/a,b"}],
            "synonym_references": [{"synonym": "example", "references": [{"id": "PMID:10967325"}]}],
        }))
        .unwrap();
        let output = refs.to_json("DOID:123", "https://example.org/doid.obo.gz");
        assert_eq!(output["xrefs"][0]["url"], "https://omim.org/entry/263000");
        assert_eq!(output["xrefs"][1], json!({"id":"MIM:PS267700"}));
        assert_eq!(
            output["definition_references"][0]["url"],
            "http://example.org/a,b"
        );
        assert_eq!(
            output["synonym_references"][0]["references"][0]["url"],
            "https://pubmed.ncbi.nlm.nih.gov/10967325/"
        );
        assert_eq!(output["term_viewers"][1]["source"], "flybase_term_report");
        assert_eq!(
            reference_url("VFB:FBbt_00001060").as_deref(),
            Some("https://www.virtualflybrain.org/reports/FBbt_00001060")
        );
        assert!(reference_url("javascript:alert(1)").is_none());
    }
}
