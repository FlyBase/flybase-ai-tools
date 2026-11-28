//! Per-gene RNA-seq profiles from the FlyBase website's release index.
use crate::{
    error::{ToolError, ToolResult},
    limits::POOL_WAIT,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{collections::HashMap, path::Path, sync::Arc};
use tokio::sync::Mutex;

const TOOL: &str = "get_report";
const METADATA: &str = "SELECT value FROM metadata WHERE key = ?1";
const PROFILE: &str = "SELECT category, value, bin FROM expression INDEXED BY lookup
    WHERE id = ?1 AND library = ?2 ORDER BY ordinal";

struct Study {
    section: &'static str,
    dataset: &'static str,
    unit: &'static str,
    website_library: &'static str,
    stored_library: &'static str,
}

const STUDIES: [Study; 5] = [
    Study {
        section: "flyatlas2",
        dataset: "FlyAtlas2",
        unit: "FPKM",
        website_library: "FlyAtlas2",
        stored_library: "FlyAtlas2",
    },
    Study {
        section: "modencode_development",
        dataset: "modENCODE_development",
        unit: "RPKM",
        website_library: "modENCODE_mRNA-Seq_development",
        stored_library: "modENCODE_mRNA-Seq_development",
    },
    Study {
        section: "modencode_tissues",
        dataset: "modENCODE_tissues",
        unit: "RPKM",
        website_library: "modENCODE_mRNA-Seq_tissues",
        stored_library: "modENCODE_mRNA-Seq_tissues",
    },
    Study {
        section: "modencode_cell_lines",
        dataset: "modENCODE_cell_lines",
        unit: "RPKM",
        website_library: "modENCODE_mRNA-Seq_cell_B",
        stored_library: "modENCODE_mRNA-Seq_cell.B",
    },
    Study {
        section: "modencode_treatments",
        dataset: "modENCODE_treatments",
        unit: "RPKM",
        website_library: "modENCODE_mRNA-Seq_treatments",
        stored_library: "modENCODE_mRNA-Seq_treatments",
    },
];

#[derive(Deserialize)]
struct ProfileMetadata {
    metadata: Map<String, Value>,
    bins: Vec<Map<String, Value>>,
    pairs: Option<Vec<[String; 3]>>,
}

struct Category {
    code: String,
    sample: String,
    label: String,
}

struct Catalog {
    study: &'static Study,
    info: ProfileMetadata,
    categories: Vec<Category>,
}

#[derive(Clone)]
pub(crate) struct QuantitativeExpression {
    db: Arc<Mutex<Connection>>,
    catalogs: Arc<HashMap<&'static str, Arc<Catalog>>>,
}

impl QuantitativeExpression {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        for (key, expected) in [
            ("schema", "1"),
            ("scope", "full-release"),
            ("complete", "true"),
            ("release", release),
        ] {
            let actual: String = db.query_row(METADATA, [key], |row| row.get(0))?;
            ensure!(
                actual == expected,
                "incompatible quantitative expression {key}"
            );
        }
        let counts: HashMap<String, u64> = read_metadata(&db, "counts")?;
        ensure!(
            counts
                .get("HT_Expression_BinData")
                .is_some_and(|&count| count > 0),
            "quantitative expression index has no expression rows"
        );
        let mut libraries: HashMap<String, Value> = read_metadata(&db, "libraries")?;
        let labels: HashMap<String, String> = read_metadata(&db, "labels")?;
        let mut ordered: HashMap<String, Vec<String>> = read_metadata(&db, "ordered")?;
        let mut catalogs = HashMap::new();
        for study in &STUDIES {
            let library = study.website_library;
            let raw_info = libraries
                .remove(library)
                .with_context(|| format!("missing metadata for {library}"))?;
            let info: ProfileMetadata = serde_json::from_value(raw_info)
                .with_context(|| format!("invalid metadata for {library}"))?;
            let codes = ordered
                .remove(library)
                .with_context(|| format!("missing categories for {library}"))?;
            ensure!(
                !codes.is_empty() && !info.metadata.is_empty() && !info.bins.is_empty(),
                "incomplete metadata for {library}"
            );
            let mut categories = Vec::with_capacity(codes.len());
            for code in codes {
                let label = labels
                    .get(&code)
                    .filter(|label| !label.is_empty())
                    .with_context(|| format!("missing label for {code}"))?
                    .clone();
                let sample = code
                    .strip_prefix("RNA-Seq_Profile_FlyAtlas2_")
                    .or_else(|| code.strip_prefix("mE_mRNA_"))
                    .unwrap_or(&code)
                    .to_owned();
                categories.push(Category {
                    code,
                    sample,
                    label,
                });
            }
            catalogs.insert(
                study.section,
                Arc::new(Catalog {
                    study,
                    info,
                    categories,
                }),
            );
        }
        db.prepare_cached(PROFILE)?;
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            catalogs: Arc::new(catalogs),
        })
    }

    pub(crate) async fn page(
        &self,
        id: String,
        section: &str,
        limit: i64,
        offset: i64,
    ) -> ToolResult<Value> {
        let catalog = self.catalogs.get(section).cloned().ok_or_else(|| {
            backend_error(format!("unknown quantitative expression section {section}"))
        })?;
        let limit = usize::try_from(limit).map_err(backend_error)?;
        let offset = usize::try_from(offset).map_err(backend_error)?;
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(|_| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "quantitative expression reader busy; try again shortly".into(),
            })?;
        tokio::task::spawn_blocking(move || read_page(&db, &catalog, &id, limit, offset))
            .await
            .map_err(backend_error)?
            .map_err(backend_error)
    }
}

fn read_metadata<T: serde::de::DeserializeOwned>(db: &Connection, key: &str) -> Result<T> {
    let raw: String = db.query_row(METADATA, [key], |row| row.get(0))?;
    serde_json::from_str(&raw).with_context(|| format!("invalid quantitative expression {key}"))
}

fn read_page(
    db: &Connection,
    catalog: &Catalog,
    id: &str,
    limit: usize,
    offset: usize,
) -> Result<Value> {
    let study = catalog.study;
    let mut stmt = db.prepare_cached(PROFILE)?;
    let mut rows = stmt.query(params![id, study.stored_library])?;
    let mut first = HashMap::new();
    while let Some(row) = rows.next()? {
        let code: String = row.get(0)?;
        // The expression plot uses the first release row for each category.
        let value: Option<f64> = row.get(1)?;
        let bin: Option<i64> = row.get(2)?;
        first
            .entry(code)
            .or_insert((value.unwrap_or(0.0), bin.unwrap_or(0)));
    }

    let observed: Vec<_> = catalog
        .categories
        .iter()
        .filter_map(|category| first.get(&category.code).map(|datum| (category, datum)))
        .collect();
    let items: Vec<_> = observed
        .iter()
        .skip(offset)
        .take(limit)
        .map(|(category, (value, bin))| {
            json!({"sample": category.sample, "label": category.label, "value": value, "bin_id": bin})
        })
        .collect();
    let count_shown = items.len();
    let next_offset = offset + count_shown;
    let has_more = next_offset < observed.len();
    Ok(json!({
        "dataset": study.dataset,
        "value_type": study.unit,
        "metadata": catalog.info.metadata,
        "bins": catalog.info.bins,
        "pairs": catalog.info.pairs,
        "items": items,
        "count_shown": count_shown,
        "has_more": has_more,
        "next_offset": has_more.then_some(next_offset),
        "source_url": format!("https://flybase.org/expression/ht_data/{id}/{}", study.website_library),
    }))
}

fn backend_error(error: impl std::fmt::Display) -> ToolError {
    tracing::error!(tool = TOOL, %error, "quantitative expression index error");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "quantitative expression data could not be read".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn pages_observed_categories_in_website_order() {
        let fixture = Fixture(std::env::temp_dir().join(format!(
            "flybase-quantitative-expression-{}",
            rand::random::<u64>()
        )));
        fs::create_dir(&fixture.0).unwrap();
        let path = fixture.0.join("expression.sqlite");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE expression(ordinal INTEGER PRIMARY KEY, id TEXT, library TEXT,
                 category TEXT, value REAL, bin INTEGER);
             CREATE INDEX lookup ON expression(id, library, ordinal);
             INSERT INTO metadata VALUES ('schema','1'),('scope','full-release'),
                 ('complete','true'),('release','FB2026_03'),
                 ('counts','{\"HT_Expression_BinData\":4}');
             INSERT INTO expression(id,library,category,value,bin) VALUES
                 ('FBgn0000001','modENCODE_mRNA-Seq_cell.B','mE_mRNA_S3_cells',11,4),
                 ('FBgn0000001','modENCODE_mRNA-Seq_cell.B','mE_mRNA_S3_cells',26,5),
                 ('FBgn0000001','modENCODE_mRNA-Seq_cell.B','mE_mRNA_hidden',200,7),
                 ('FBgn0000001','modENCODE_mRNA-Seq_cell.B','mE_mRNA_S2R+_cells',0,1);",
        )
        .unwrap();
        let mut libraries = Map::new();
        let mut ordered = Map::new();
        for study in &STUDIES {
            libraries.insert(
                study.website_library.to_owned(),
                json!({
                    "metadata": {"categoryHeading":"Sample"},
                    "bins":[{"binName":"no/extremely low expression","min":0,"max":0}],
                    "pairs":null
                }),
            );
            ordered.insert(
                study.website_library.to_owned(),
                json!(["mE_mRNA_S2R+_cells", "mE_mRNA_S1_cells", "mE_mRNA_S3_cells"]),
            );
        }
        let labels = json!({
            "mE_mRNA_S2R+_cells":"Schneider line 2 S2R+",
            "mE_mRNA_S1_cells":"Schneider line 1",
            "mE_mRNA_S3_cells":"Schneider line 3"
        });
        for (key, value) in [
            ("libraries", Value::Object(libraries)),
            ("ordered", Value::Object(ordered)),
            ("labels", labels),
        ] {
            db.execute(
                "INSERT INTO metadata VALUES (?1,?2)",
                params![key, value.to_string()],
            )
            .unwrap();
        }
        drop(db);
        assert!(QuantitativeExpression::load(&path, "FB2026_04").is_err());
        let source = QuantitativeExpression::load(&path, "FB2026_03").unwrap();
        let atlas = source
            .page("FBgn0000001".into(), "flyatlas2", 1, 0)
            .await
            .unwrap();
        assert_eq!(atlas["value_type"], "FPKM");
        let load_page =
            |id: &str, offset| source.page(id.to_owned(), "modencode_cell_lines", 1, offset);
        let first = load_page("FBgn0000001", 0).await.unwrap();
        assert_eq!(first["dataset"], "modENCODE_cell_lines");
        assert_eq!(first["value_type"], "RPKM");
        assert_eq!(
            first["items"],
            json!([
                {"sample":"S2R+_cells","label":"Schneider line 2 S2R+","value":0.0,"bin_id":1}
            ])
        );
        assert_eq!(first["count_shown"], 1);
        assert_eq!(first["has_more"], true);
        assert_eq!(first["next_offset"], 1);
        assert!(
            first["source_url"]
                .as_str()
                .unwrap()
                .ends_with("/FBgn0000001/modENCODE_mRNA-Seq_cell_B")
        );

        let second = load_page("FBgn0000001", 1).await.unwrap();
        assert_eq!(
            second["items"],
            json!([
                {"sample":"S3_cells","label":"Schneider line 3","value":11.0,"bin_id":4}
            ])
        );
        assert_eq!(second["has_more"], false);
        assert_eq!(second["next_offset"], Value::Null);

        for empty in [
            load_page("FBgn0000001", 2).await.unwrap(),
            load_page("FBgn0000002", 0).await.unwrap(),
        ] {
            assert_eq!(empty["items"], json!([]));
            assert_eq!(empty["count_shown"], 0);
            assert_eq!(empty["has_more"], false);
            assert_eq!(empty["next_offset"], Value::Null);
        }
    }
}
