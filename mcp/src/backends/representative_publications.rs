//! Release-designated publications, in gene-report order.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::BufReader,
    path::Path,
};

#[derive(Deserialize)]
pub(crate) struct RepresentativePublications {
    release: String,
    gene_count: usize,
    genes: HashMap<String, Vec<String>>,
}

fn accession(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix)
        .is_some_and(|s| s.len() == 7 && s.bytes().all(|b| b.is_ascii_digit()))
}

impl RepresentativePublications {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
        ensure!(
            file.metadata()?.len() <= 64 * 1024 * 1024,
            "oversized publication index"
        );
        let index: Self = serde_json::from_reader(BufReader::new(file))?;
        ensure!(
            index.release == release
                && index.gene_count > 0
                && index.gene_count == index.genes.len(),
            "incorrect release or incomplete gene publication index"
        );
        for (gene, ids) in &index.genes {
            let mut seen = HashSet::new();
            ensure!(
                accession(gene, "FBgn")
                    && ids
                        .iter()
                        .all(|id| accession(id, "FBrf") && seen.insert(id)),
                "invalid representative bibliography for {gene}"
            );
        }
        Ok(index)
    }

    pub(crate) fn page(&self, gene: &str, offset: i64, limit: i64) -> Option<Value> {
        let publications = self.genes.get(gene)?;
        let rows = publications.iter().enumerate().skip(offset as usize).take(limit as usize + 1)
            .map(|(ordinal, id)| json!({"rank": ordinal + 1, "id": id, "link": crate::output::report_link(id)})).collect();
        let mut page = crate::report::offset_page(rows, limit, offset);
        page["total"] = json!(publications.len());
        Some(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_empty_missing_and_ranked_pages() {
        let index: RepresentativePublications = serde_json::from_value(json!({"release":"FB2026_03","gene_count":2,"genes":{"FBgn0000001":[],"FBgn0000003":["FBrf0040773","FBrf0089450"]}})).unwrap();
        assert_eq!(index.page("FBgn0000003", 0, 1).unwrap()["next_offset"], 1);
        let last = index.page("FBgn0000003", 1, 1).unwrap();
        assert_eq!(last["items"][0]["rank"], 2);
        assert_eq!(last["items"][0]["id"], "FBrf0089450");
        assert_eq!(last["total"], 2);
        assert!(last["next_offset"].is_null());
        assert_eq!(index.page("FBgn0000001", 0, 1).unwrap()["total"], 0);
        assert!(index.page("FBgn0000099", 0, 1).is_none());
    }
}
