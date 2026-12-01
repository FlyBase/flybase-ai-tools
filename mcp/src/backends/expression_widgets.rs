//! Read the FlyBase website's immutable, full-release widget index.
use crate::{
    error::{ToolError, ToolResult},
    limits::{MAX_JSON_BYTES, POOL_WAIT},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::Arc,
};
use tokio::sync::Mutex;

const TOOL: &str = "get_report";
const MAX_COMPONENT_BYTES: i64 = 16 * 1024 * 1024;
const COMPONENT: &str = "SELECT CASE WHEN length(CAST(value AS BLOB)) <= ?3 THEN value END
    FROM components WHERE kind = ?1 AND id = ?2";
const RIBBONS: &[&str] = &[
    "ribbon/expression/anatomy",
    "ribbon/expression/flycellatlas",
    "ribbon/expression/stages",
];
const DISEASE_RIBBONS: &[(&str, &str)] = &[
    ("disease_ribbon_all", "ribbon/disease/all"),
    ("disease_ribbon_infection", "ribbon/disease/infection"),
    (
        "disease_ribbon_anatomical_entity",
        "ribbon/disease/anatomical_entity",
    ),
    (
        "disease_ribbon_proliferation",
        "ribbon/disease/proliferation",
    ),
    ("disease_ribbon_other", "ribbon/disease/other"),
];
const HAS_GENE_COMPONENT: &str = "SELECT EXISTS(
    SELECT 1 FROM components WHERE kind = ?1 AND id GLOB 'FBgn[0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
)";

#[derive(Clone)]
pub(crate) struct ExpressionWidgets {
    db: Arc<Mutex<Connection>>,
    labels: Arc<HashMap<String, String>>,
    disease_ribbons: bool,
}

impl ExpressionWidgets {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        let meta = |key: &str| -> rusqlite::Result<String> {
            db.query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
                row.get(0)
            })
        };
        for (key, expected) in [
            ("schema", "1"),
            ("release", release),
            ("scope", "full-release"),
            ("complete", "true"),
        ] {
            ensure!(
                meta(key)? == expected,
                "incompatible expression widget index {key}"
            );
        }
        let labels: HashMap<String, String> = serde_json::from_str(&meta("labels")?)?;
        ensure!(!labels.is_empty(), "missing proteome stage labels");
        for &kind in RIBBONS {
            let raw = read_component(&db, kind, "__empty__")?
                .with_context(|| format!("missing default categories for {kind}"))?;
            let stages = kind == "ribbon/expression/stages";
            let categories = ribbon_rows(&raw, stages)?;
            ensure!(
                categories.iter().all(|category| if stages {
                    category["expression_bin"] == 0
                } else {
                    category["num_annotations"] == 0
                        && category["descendant_terms"]
                            .as_array()
                            .is_some_and(Vec::is_empty)
                }),
                "nonempty default categories for {kind}"
            );
        }
        for &kind in RIBBONS.iter().chain(std::iter::once(&"proteome")) {
            ensure!(
                db.prepare_cached(HAS_GENE_COMPONENT)?
                    .query_row([kind], |row| row.get::<_, bool>(0))?,
                "missing gene components for {kind}"
            );
        }
        let mut disease_views = 0;
        for &(_, kind) in DISEASE_RIBBONS {
            let has_genes = db
                .prepare_cached(HAS_GENE_COMPONENT)?
                .query_row([kind], |row| row.get::<_, bool>(0))?;
            let default = read_component(&db, kind, "__empty__")?;
            if !has_genes && default.is_none() {
                continue;
            }
            let default =
                default.with_context(|| format!("missing default categories for {kind}"))?;
            ensure!(has_genes, "missing gene components for {kind}");
            let rows = disease_rows(&default)?;
            ensure!(
                rows.iter().all(|row| row["num_annotations"] == 0),
                "nonempty default categories for {kind}"
            );
            disease_views += 1;
        }
        ensure!(
            disease_views == 0 || disease_views == DISEASE_RIBBONS.len(),
            "incomplete disease ribbon views"
        );
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            labels: Arc::new(labels),
            disease_ribbons: disease_views != 0,
        })
    }

    pub(crate) async fn section(
        &self,
        id: String,
        name: &str,
        limit: i64,
        offset: i64,
    ) -> ToolResult<Value> {
        let disease_kind = DISEASE_RIBBONS
            .iter()
            .find_map(|&(section, kind)| (section == name).then_some(kind));
        if disease_kind.is_some() && !self.disease_ribbons {
            return Err(ToolError::BackendUnavailable {
                tool: TOOL,
                message: "disease summary ribbons are unavailable for this release".into(),
            });
        }
        let kind = match name {
            "developmental_proteome" => "proteome",
            "expression_ribbon_anatomy" => "ribbon/expression/anatomy",
            "expression_ribbon_flycellatlas" => "ribbon/expression/flycellatlas",
            "expression_ribbon_stages" => "ribbon/expression/stages",
            _ => disease_kind.ok_or_else(|| backend_error("unknown website widget section"))?,
        };
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(|_| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "website widget reader busy; try again shortly".into(),
            })?;
        let labels = Arc::clone(&self.labels);
        tokio::task::spawn_blocking(move || {
            let raw = read_component(&db, kind, &id).map_err(backend_error)?;
            let raw = match raw {
                Some(raw) => raw,
                None if kind == "proteome" => "null".into(),
                None => read_component(&db, kind, "__empty__")
                    .map_err(backend_error)?
                    .ok_or_else(|| backend_error("missing default ribbon categories"))?,
            };
            drop(db);
            let rows = if disease_kind.is_some() {
                disease_rows(&raw)
            } else if kind == "proteome" {
                proteome_rows(&raw, &labels)
            } else {
                ribbon_rows(&raw, kind == "ribbon/expression/stages")
            }
            .map_err(backend_error)?;
            paginate(rows, limit, offset)
        })
        .await
        .map_err(backend_error)?
    }
}

fn backend_error(error: impl std::fmt::Display) -> ToolError {
    tracing::error!(tool = TOOL, %error, "website widget index error");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "website widget data could not be read".into(),
    }
}

fn read_component(db: &Connection, kind: &str, id: &str) -> Result<Option<String>> {
    let raw: Option<Option<String>> = db
        .prepare_cached(COMPONENT)?
        .query_row((kind, id, MAX_COMPONENT_BYTES), |row| row.get(0))
        .optional()?;
    raw.map(|row| row.context("website widget component exceeds its size limit"))
        .transpose()
}

#[derive(Deserialize)]
struct Ribbon {
    slim_ids_order: Vec<String>,
    slim_names_order: Vec<String>,
    ribbon: HashMap<String, Map<String, Value>>,
}

fn ribbon_rows(raw: &str, stages: bool) -> Result<Vec<Value>> {
    let Ribbon {
        slim_ids_order,
        slim_names_order,
        mut ribbon,
    } = serde_json::from_str(raw)?;
    ensure!(
        !slim_ids_order.is_empty() && slim_ids_order.len() == slim_names_order.len(),
        "invalid ribbon order"
    );
    slim_ids_order
        .into_iter()
        .map(|id| {
            let mut category = ribbon.remove(&id).context("missing ribbon category")?;
            ensure!(
                category.get("name").is_some_and(Value::is_string),
                "invalid ribbon label"
            );
            let descendants = category
                .get("descendant_terms")
                .and_then(Value::as_array)
                .context("invalid ribbon descendants")?;
            if stages {
                // The stage ribbon encodes its displayed bin as this array length.
                let bin = descendants.len();
                category.remove("descendant_terms");
                category.insert("expression_bin".into(), json!(bin));
            }
            category.insert("id".into(), json!(id));
            Ok(Value::Object(category))
        })
        .collect()
}

fn disease_rows(raw: &str) -> Result<Vec<Value>> {
    let rows = ribbon_rows(raw, false)?;
    for category in &rows {
        let descendants = category["descendant_terms"]
            .as_array()
            .context("invalid disease ribbon terms")?;
        ensure!(
            category["num_annotations"].as_u64() == Some(descendants.len() as u64),
            "invalid disease ribbon category count"
        );
        let mut distinct_terms = HashSet::new();
        ensure!(
            category["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("DOID:"))
                && descendants.iter().all(|term| {
                    term["id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("DOID:") && distinct_terms.insert(id))
                        && term["name"].is_string()
                }),
            "invalid disease ribbon term"
        );
    }
    Ok(rows)
}

#[derive(Deserialize)]
struct Proteome {
    experiments: Vec<BTreeMap<String, Map<String, Value>>>,
}

fn proteome_rows(raw: &str, labels: &HashMap<String, String>) -> Result<Vec<Value>> {
    let Some(gene) = serde_json::from_str::<Option<Proteome>>(raw)? else {
        return Ok(Vec::new());
    };
    let mut groups = gene.experiments;
    // FlyBase orders time points by the greatest stage order in each group.
    let max_order = |group: &BTreeMap<_, Map<_, _>>| {
        group
            .values()
            .flat_map(|experiment| {
                experiment
                    .get("stages")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
            })
            .filter_map(|stage| stage["order"].as_f64())
            .fold(f64::NEG_INFINITY, f64::max)
    };
    groups.sort_by(|a, b| max_order(a).total_cmp(&max_order(b)));
    groups
        .into_iter()
        .flat_map(BTreeMap::into_values)
        .map(|mut row| {
            let id = row
                .get("id")
                .and_then(Value::as_str)
                .context("missing proteome library")?;
            let label = labels.get(id).context("missing proteome stage label")?;
            let lfq_value = row.get("lfq").context("missing proteome LFQ")?;
            let lfq = lfq_value
                .as_f64()
                .or_else(|| lfq_value.as_str()?.parse().ok())
                .filter(|value| value.is_finite() && *value >= 0.0)
                .context("invalid proteome LFQ")?;
            let plot_value = if lfq < 10_000_000.0 {
                (lfq / 10_000.0).round() / 100.0
            } else if lfq < 100_000_000.0 {
                (lfq / 100_000.0).round() / 10.0
            } else {
                (lfq / 1_000_000.0).round()
            };
            row.insert("label".into(), json!(label));
            row.insert("plot_value".into(), json!(plot_value));
            // The plots color values at or below the rounded detection limit gray.
            row.insert(
                "at_or_below_detection_limit".into(),
                json!(plot_value <= 3.86),
            );
            Ok(Value::Object(row))
        })
        .collect()
}

fn paginate(rows: Vec<Value>, limit: i64, offset: i64) -> ToolResult<Value> {
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut has_more = false;
    for row in rows.into_iter().skip(offset as usize) {
        let len = serde_json::to_vec(&row).map_err(backend_error)?.len() + 1;
        // Reserve space for the page fields and outer report envelope.
        if items.len() as i64 == limit || bytes + len > MAX_JSON_BYTES - 1024 {
            if items.is_empty() {
                return Err(ToolError::LimitExceeded {
                    tool: TOOL,
                    message: format!(
                        "one complete website widget row at offset {offset} exceeds the response size limit"
                    ),
                });
            }
            has_more = true;
            break;
        }
        bytes += len;
        items.push(row);
    }
    let count = items.len();
    Ok(json!({
        "items": items,
        "count_shown": count,
        "has_more": has_more,
        "next_offset": has_more.then_some(offset + count as i64),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_keep_the_website_order_and_displayed_bin() {
        let data = r#"{
            "slim_ids_order": ["embryo", "adult"],
            "slim_names_order": ["embryo", "adult"],
            "ribbon": {
                "adult": {"name": "adult", "descendant_terms": []},
                "embryo": {"name": "embryo", "descendant_terms": [{"id": "fake_0"}]}
            }
        }"#;
        let page = paginate(ribbon_rows(data, true).unwrap(), 1, 0).unwrap();
        assert_eq!(
            page["items"],
            json!([{"id":"embryo","name":"embryo","expression_bin":1}])
        );
        assert_eq!(page["next_offset"], 1);
        let page = paginate(ribbon_rows(data, true).unwrap(), 1, 1).unwrap();
        assert_eq!(
            page["items"],
            json!([{"id":"adult","name":"adult","expression_bin":0}])
        );
        assert_eq!(page["next_offset"], Value::Null);
    }

    #[test]
    fn proteome_preserves_raw_lfq_and_orders_by_maximum_stage() {
        let data = r#"{
            "experiments": [
                {"larva": {"id": "larva", "lfq": "100500000", "stages": [{"order": 10}, {"order": 20}]}},
                {"egg": {"id": "egg", "lfq": "3858948", "stages": [{"order": 15}]}},
                {"pupa": {"id": "pupa", "lfq": "12150000", "stages": [{"order": 30}]}}
            ]
        }"#;
        let labels = HashMap::from([
            ("larva".into(), "larva L1".into()),
            ("egg".into(), "egg".into()),
            ("pupa".into(), "pupa 1d".into()),
        ]);
        let rows = proteome_rows(data, &labels).unwrap();
        assert_eq!(rows[0]["lfq"], "3858948");
        assert_eq!(rows[0]["plot_value"], 3.86);
        assert_eq!(rows[0]["at_or_below_detection_limit"], true);
        assert_eq!(rows[1]["label"], "larva L1");
        assert_eq!(rows[1]["plot_value"], 101.0);
        assert_eq!(rows[2]["plot_value"], 12.2);
        assert_eq!(rows[2]["at_or_below_detection_limit"], false);
        assert!(proteome_rows(data, &HashMap::new()).is_err());
        for invalid in ["-1", "NaN", "unavailable"] {
            let invalid_data = data.replace("3858948", invalid);
            assert!(proteome_rows(&invalid_data, &labels).is_err());
        }
    }

    #[test]
    fn pages_use_whole_rows_at_the_byte_boundary() {
        let item = json!({"data": "x".repeat(MAX_JSON_BYTES / 2)});
        let rows = vec![item.clone(), item.clone()];
        let page = paginate(rows.clone(), 5, 0).unwrap();
        assert_eq!(page["items"], json!([item]));
        assert_eq!(page["next_offset"], 1);
        let page = paginate(rows.clone(), 5, 1).unwrap();
        assert_eq!(page["items"], json!([item]));
        assert_eq!(page["next_offset"], Value::Null);
        assert_eq!(paginate(rows, 5, 2).unwrap()["count_shown"], 0);
        let oversized = json!("x".repeat(MAX_JSON_BYTES));
        assert!(matches!(
            paginate(vec![oversized], 5, 0),
            Err(ToolError::LimitExceeded { .. })
        ));
    }

    struct TestIndex(std::path::PathBuf);

    impl Drop for TestIndex {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn fixture() -> (TestIndex, Connection) {
        let path = TestIndex(std::env::temp_dir().join(format!(
            "flybase-widget-{}-{}.sqlite",
            std::process::id(),
            rand::random::<u64>()
        )));
        let db = Connection::open(&path.0).unwrap();
        db.execute_batch(
            r#"CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO metadata VALUES
                 ('schema','1'),('scope','full-release'),('complete','true'),
                 ('release','FB2026_03'),('labels','{"sample":"stage"}');
             CREATE TABLE components(kind TEXT, id TEXT, value TEXT NOT NULL, PRIMARY KEY(kind,id));
             INSERT INTO components VALUES ('proteome','FBgn0000001','null');"#,
        )
        .unwrap();
        let baseline = json!({
            "slim_ids_order": ["adult"],
            "slim_names_order": ["adult"],
            "ribbon": {"adult": {"name": "adult", "num_annotations": 0, "descendant_terms": []}},
        });
        for &kind in RIBBONS {
            let mut populated = baseline.clone();
            populated["ribbon"]["adult"]["num_annotations"] = json!(2);
            populated["ribbon"]["adult"]["descendant_terms"] =
                json!([{"id": "FBbt:00000001"}, {"id": "FBbt:00000001"}]);
            for (id, value) in [("__empty__", &baseline), ("FBgn0000001", &populated)] {
                db.execute(
                    "INSERT INTO components VALUES (?1, ?2, ?3)",
                    (kind, id, value.to_string()),
                )
                .unwrap();
            }
        }
        (path, db)
    }

    #[tokio::test]
    async fn native_index_keeps_descendants_and_serves_empty_fallbacks() {
        let (index, db) = fixture();
        db.execute(
            "INSERT INTO components VALUES ('proteome','FBgn0000003',CAST(zeroblob(?1) AS TEXT))",
            [MAX_COMPONENT_BYTES + 1],
        )
        .unwrap();
        assert!(
            read_component(&db, "proteome", "FBgn0000003")
                .unwrap_err()
                .to_string()
                .contains("exceeds its size limit")
        );
        drop(db);
        let widgets = ExpressionWidgets::load(&index.0, "FB2026_03").unwrap();
        for id in ["FBgn0000001", "FBgn0000002"] {
            let page = widgets
                .section(id.into(), "developmental_proteome", 10, 0)
                .await
                .unwrap();
            assert_eq!(page["items"], json!([]));
        }
        let populated = widgets
            .section("FBgn0000001".into(), "expression_ribbon_anatomy", 10, 0)
            .await
            .unwrap();
        assert_eq!(
            populated["items"][0]["descendant_terms"],
            json!([{"id": "FBbt:00000001"}, {"id": "FBbt:00000001"}])
        );
        let empty = widgets
            .section("FBgn0000002".into(), "expression_ribbon_anatomy", 10, 0)
            .await
            .unwrap();
        assert_eq!(
            empty["items"],
            json!([{"id": "adult", "name": "adult", "num_annotations": 0, "descendant_terms": []}])
        );
        assert!(matches!(
            widgets
                .section("FBgn0000003".into(), "developmental_proteome", 10, 0)
                .await,
            Err(ToolError::BackendUnavailable { .. })
        ));
        assert!(matches!(
            widgets
                .section("FBgn0000001".into(), "disease_ribbon_all", 10, 0)
                .await,
            Err(ToolError::BackendUnavailable { .. })
        ));
    }

    #[tokio::test]
    async fn disease_views_preserve_overlapping_terms_and_page_categories() {
        let (index, db) = fixture();
        let baseline = json!({
            "slim_ids_order": ["DOID:630", "DOID:17"],
            "slim_names_order": ["genetic", "musculoskeletal system"],
            "ribbon": {
                "DOID:17": {"name": "musculoskeletal system", "num_annotations": 0, "descendant_terms": []},
                "DOID:630": {"name": "genetic", "num_annotations": 0, "descendant_terms": []},
            },
        });
        let term =
            json!({"id": "DOID:0080309", "name": "infantile-onset myofibrillar myopathy-2B"});
        let mut populated = baseline.clone();
        for id in ["DOID:630", "DOID:17"] {
            populated["ribbon"][id]["num_annotations"] = json!(1);
            populated["ribbon"][id]["descendant_terms"] = json!([term]);
        }
        for &(_, kind) in DISEASE_RIBBONS {
            for (id, value) in [("__empty__", &baseline), ("FBgn0000001", &populated)] {
                db.execute(
                    "INSERT INTO components VALUES (?1,?2,?3)",
                    (kind, id, value.to_string()),
                )
                .unwrap();
            }
        }
        drop(db);
        let widgets = ExpressionWidgets::load(&index.0, "FB2026_03").unwrap();
        for &(section, _) in DISEASE_RIBBONS {
            let first = widgets
                .section("FBgn0000001".into(), section, 1, 0)
                .await
                .unwrap();
            let second = widgets
                .section("FBgn0000001".into(), section, 1, 1)
                .await
                .unwrap();
            assert_eq!(first["next_offset"], 1);
            assert_eq!(second["next_offset"], Value::Null);
            assert_eq!(first["items"][0]["id"], "DOID:630");
            assert_eq!(second["items"][0]["id"], "DOID:17");
            assert_eq!(first["items"][0]["descendant_terms"], json!([term]));
            assert_eq!(second["items"][0]["descendant_terms"], json!([term]));
            let empty = widgets
                .section("FBgn0000002".into(), section, 10, 0)
                .await
                .unwrap();
            assert!(
                empty["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|row| row["num_annotations"] == 0)
            );
        }
    }

    #[test]
    fn incomplete_or_nonempty_defaults_fail_startup() {
        let (index, db) = fixture();
        drop(db);
        assert!(
            ExpressionWidgets::load(&index.0, "FB2026_04")
                .err()
                .unwrap()
                .to_string()
                .contains("release")
        );

        let db = Connection::open(&index.0).unwrap();
        db.execute_batch(
            "DELETE FROM components WHERE kind='ribbon/expression/stages' AND id <> '__empty__';",
        )
        .unwrap();
        drop(db);
        assert!(
            ExpressionWidgets::load(&index.0, "FB2026_03")
                .err()
                .unwrap()
                .to_string()
                .contains("missing gene components")
        );

        let db = Connection::open(&index.0).unwrap();
        db.execute_batch(
            "UPDATE components SET value = (
                SELECT value FROM components WHERE kind='ribbon/expression/anatomy' AND id='FBgn0000001'
             ) WHERE kind='ribbon/expression/anatomy' AND id='__empty__';"
        ).unwrap();
        drop(db);
        assert!(
            ExpressionWidgets::load(&index.0, "FB2026_03")
                .err()
                .unwrap()
                .to_string()
                .contains("nonempty default categories")
        );
    }
}
