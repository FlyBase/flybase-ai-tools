//! Public search choices projected from the worker's mounted BLAST catalogue.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::BufReader,
    path::Path,
};

#[derive(Deserialize)]
struct FileCatalogue {
    version: Option<String>,
    databases: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    species: String,
    category: String,
    protein: bool,
}

pub(crate) struct BlastCatalogue {
    pub version: Option<String>,
    by_database: BTreeMap<String, BTreeSet<String>>,
    pub species: BTreeSet<String>,
}

impl BlastCatalogue {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let input = File::open(path).with_context(|| format!("open {}", path.display()))?;
        ensure!(
            input.metadata()?.len() <= 8 * 1024 * 1024,
            "oversized BLAST catalogue"
        );
        let file: FileCatalogue = serde_json::from_reader(BufReader::new(input))
            .with_context(|| format!("parse catalogue {}", path.display()))?;
        let mut by_database = BTreeMap::<String, BTreeSet<String>>::new();
        let mut species = BTreeSet::new();
        let mut skipped = BTreeMap::<String, usize>::new();
        for row in file.databases {
            let database = crate::tools::blast::Database::ALL
                .iter()
                .find(|d| d.as_str() == row.category);
            // The worker may also host categories outside the public BLAST contract.
            let Some(database) = database else {
                *skipped.entry(row.category).or_default() += 1;
                continue;
            };
            ensure!(
                database.is_protein() == row.protein,
                "incorrect molecule type for {}",
                row.category
            );
            ensure!(
                !row.species.is_empty()
                    && row.species.len() <= 32
                    && row
                        .species
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "invalid BLAST species {:?} for {}",
                row.species,
                row.category
            );
            let mut code = row.species;
            code[..1].make_ascii_uppercase();
            species.insert(code.clone());
            ensure!(
                by_database
                    .entry(row.category.clone())
                    .or_default()
                    .insert(code.clone()),
                "duplicate BLAST catalogue pair {} / {}",
                row.category,
                code
            );
        }
        ensure!(
            !by_database.is_empty(),
            "no supported BLAST databases in catalogue"
        );
        if !skipped.is_empty() {
            tracing::warn!(?skipped, "skipped BLAST categories outside the MCP schema");
        }
        let pairs: usize = by_database.values().map(BTreeSet::len).sum();
        tracing::info!(version=?file.version, pairs, species=species.len(), databases=by_database.len(), "loaded BLAST catalogue");
        Ok(Self {
            version: file.version,
            by_database,
            species,
        })
    }

    pub(crate) fn for_database(&self, database: &str) -> Option<&BTreeSet<String>> {
        self.by_database.get(database)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalogue_requires_consistent_distinct_pairs() {
        let path =
            std::env::temp_dir().join(format!("catalogue-{:032x}.json", rand::random::<u128>()));
        let valid =
            json!({"species":"dmir","category":"assembly","protein":false,"prefix":"ignored"});
        let unknown = json!({"species":"dmir","category":"unrecognized","protein":false});
        for rows in [
            json!([]),
            json!([unknown]),
            json!([valid, valid]),
            json!([{"species":"dmir","category":"translation","protein":false}]),
            json!([{"species":"","category":"assembly","protein":false}]),
        ] {
            std::fs::write(&path, json!({"databases":rows}).to_string()).unwrap();
            assert!(BlastCatalogue::load(&path).is_err());
        }
        std::fs::write(&path, json!({"databases":[valid,unknown]}).to_string()).unwrap();
        let catalogue = BlastCatalogue::load(&path).unwrap();
        assert_eq!(catalogue.species.len(), 1);
        assert!(catalogue.version.is_none());
        std::fs::remove_file(path).unwrap();
    }
}
