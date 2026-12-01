//! Release-indexed Fly Cell Atlas and microRNA measurements, in display order.
use crate::{
    error::{ToolError, ToolResult},
    limits::POOL_WAIT,
    report::offset_page,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, sync::Arc};
use tokio::sync::Mutex;

const STUDIES: [(&str, &str, &str); 5] = [
    ("flycellatlas", "flycellatlas", "mean expression"),
    ("mirna_flyatlas2", "mirna-flyatlas2", "TPM"),
    ("mirna_lai_development", "mirna-lai-development", "RPMM"),
    ("mirna_lai_tissues", "mirna-lai-tissues", "RPMM"),
    ("mirna_lai_cell_lines", "mirna-lai-cells", "RPMM"),
];

#[derive(Clone)]
pub(crate) struct Bargraphs {
    db: Arc<Mutex<Connection>>,
    studies: Arc<HashMap<&'static str, Value>>,
}

impl Bargraphs {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        for (key, expected) in [("schema", "1"), ("release", release), ("complete", "true")] {
            let value: String =
                db.query_row("SELECT value FROM metadata WHERE key=?1", [key], |r| {
                    r.get(0)
                })?;
            ensure!(value == expected, "incompatible expression bargraph {key}");
        }
        let mut studies = HashMap::new();
        for (section, dataset, unit) in STUDIES {
            let raw: String = db.query_row(
                "SELECT info FROM studies WHERE section=?1",
                [section],
                |r| r.get(0),
            )?;
            let mut info: Value = serde_json::from_str(&raw)?;
            ensure!(
                info["metadata"].is_object()
                    && info["bins"].is_array()
                    && info.get("pairs").is_some(),
                "invalid metadata for {section}"
            );
            let exists: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM profiles WHERE section=?1)",
                [section],
                |r| r.get(0),
            )?;
            ensure!(exists, "empty expression study {section}");
            info["dataset"] = json!(dataset);
            info["value_type"] = json!(unit);
            if section == "flycellatlas" {
                info["measurement_scope"] = json!(
                    "The high-level cell-type summary reports mean expression and percent expressing, derived from finer clusters. In the detailed cluster file, mean expression is across cells where the gene was detected and spread is the fraction detected among all cells in that cluster. The high-level file does not specify the cluster weights. For numbers of assayed and expressing cells, consult the primary atlas."
                );
                info["download_guide"] =
                    json!("https://wiki.flybase.org/wiki/FlyBase:Downloads_Overview");
            }
            studies.insert(section, info);
        }
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            studies: Arc::new(studies),
        })
    }

    pub(crate) async fn page(
        &self,
        id: String,
        section: &str,
        limit: i64,
        offset: i64,
    ) -> ToolResult<Value> {
        let (&key, meta) = self
            .studies
            .get_key_value(section)
            .context("unknown expression study")
            .map_err(backend_error)?;
        let mut page = meta.clone();
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(backend_error)?;
        tokio::task::spawn_blocking(move || -> Result<Value> {
            let raw: Option<String> = db
                .query_row(
                    "SELECT items FROM profiles WHERE section=?1 AND gene=?2",
                    params![key, id],
                    |r| r.get(0),
                )
                .optional()?;
            let rows: Vec<Value> = match raw {
                Some(s) => serde_json::from_str(&s)?,
                None => Vec::new(),
            };
            let selected = rows
                .into_iter()
                .skip(usize::try_from(offset)?)
                .take(usize::try_from(limit)? + 1)
                .collect();
            let pagination = offset_page(selected, limit, offset);
            page.as_object_mut()
                .context("invalid expression metadata")?
                .extend(pagination.as_object().context("invalid page")?.clone());
            page["source_url"] = json!(format!(
                "https://flybase.org/api/bargraph/expression/{}/{id}",
                page["dataset"]
                    .as_str()
                    .context("missing expression dataset")?
            ));
            Ok(page)
        })
        .await
        .map_err(backend_error)?
        .map_err(backend_error)
    }
}

fn backend_error(e: impl std::fmt::Display) -> ToolError {
    tracing::error!(tool="get_report",%e,"expression bargraph read failed");
    ToolError::BackendUnavailable {
        tool: "get_report",
        message: "cell-type or microRNA expression data could not be read".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn pages_supplied_rows_and_leaves_absent_profiles_empty() {
        let path = std::env::temp_dir().join(format!(
            "flybase-bargraphs-{}.sqlite",
            rand::random::<u64>()
        ));
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT);
            INSERT INTO metadata VALUES ('schema','1'),('release','FB2026_03'),('complete','true');
            CREATE TABLE studies(section TEXT PRIMARY KEY, info TEXT);
            CREATE TABLE profiles(section TEXT, gene TEXT, items TEXT, PRIMARY KEY(section,gene));",
        )
        .unwrap();
        for (section, _, _) in STUDIES {
            db.execute(
                "INSERT INTO studies VALUES (?1,?2)",
                params![
                    section,
                    r#"{"bins":[],"metadata":{"pageHeading":"expression"},"pairs":{}}"#
                ],
            )
            .unwrap();
            db.execute(
                "INSERT INTO profiles VALUES (?1,'FBgn0000001',?2)",
                params![
                    section,
                    r#"[{"value":0,"percent_expressing":0},{"value":123,"percent_expressing":14}]"#
                ],
            )
            .unwrap();
        }
        drop(db);
        assert!(Bargraphs::load(&path, "FB2026_02").is_err());
        let plots = Bargraphs::load(&path, "FB2026_03").unwrap();
        let first = plots
            .page("FBgn0000001".into(), "flycellatlas", 1, 0)
            .await
            .unwrap();
        assert!(
            first["measurement_scope"]
                .as_str()
                .unwrap()
                .contains("cells where the gene was detected")
        );
        assert_eq!(
            first["download_guide"],
            "https://wiki.flybase.org/wiki/FlyBase:Downloads_Overview"
        );
        assert_eq!(first["items"][0]["value"], 0);
        assert_eq!(first["next_offset"], 1);
        let last = plots
            .page("FBgn0000001".into(), "flycellatlas", 1, 1)
            .await
            .unwrap();
        assert_eq!(last["items"][0]["percent_expressing"], 14);
        assert_eq!(last["next_offset"], Value::Null);
        let empty = plots
            .page("FBgn0000002".into(), "mirna_lai_cell_lines", 1, 0)
            .await
            .unwrap();
        assert!(empty.get("measurement_scope").is_none());
        assert!(empty.get("download_guide").is_none());
        assert_eq!(empty["items"], json!([]));
        assert_eq!(empty["value_type"], "RPMM");
        assert_eq!(
            empty["source_url"],
            "https://flybase.org/api/bargraph/expression/mirna-lai-cells/FBgn0000002"
        );
        drop(plots);
        std::fs::remove_file(path).unwrap();
    }
}
