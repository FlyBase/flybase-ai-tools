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
    collections::{BTreeMap, HashMap},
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

#[derive(Clone)]
pub(crate) struct ExpressionWidgets {
    db: Arc<Mutex<Connection>>,
    labels: Arc<HashMap<String, String>>,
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
        for kind in RIBBONS {
            let raw = read_component(&db, kind, "__empty__")?
                .with_context(|| format!("missing default categories for {kind}"))?;
            ribbon_rows(&raw, *kind == "ribbon/expression/stages")?;
        }
        ensure!(
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM components WHERE kind = 'proteome')",
                [],
                |row| row.get::<_, bool>(0),
            )?,
            "missing proteome components"
        );
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            labels: Arc::new(labels),
        })
    }

    pub(crate) async fn section(
        &self,
        id: String,
        name: &str,
        limit: i64,
        offset: i64,
    ) -> ToolResult<Value> {
        let kind = match name {
            "developmental_proteome" => "proteome",
            "expression_ribbon_anatomy" => "ribbon/expression/anatomy",
            "expression_ribbon_flycellatlas" => "ribbon/expression/flycellatlas",
            "expression_ribbon_stages" => "ribbon/expression/stages",
            _ => return Err(backend_error("unknown expression widget section")),
        };
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(|_| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "expression widget reader busy; try again shortly".into(),
            })?;
        let labels = Arc::clone(&self.labels);
        tokio::task::spawn_blocking(move || {
            let raw = read_component(&db, kind, &id).map_err(backend_error)?;
            let rows = if kind == "proteome" {
                proteome_rows(raw.as_deref().unwrap_or("null"), &labels)
            } else {
                let raw = match raw {
                    Some(raw) => raw,
                    None => read_component(&db, kind, "__empty__")
                        .map_err(backend_error)?
                        .ok_or_else(|| backend_error("missing default ribbon categories"))?,
                };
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
    tracing::error!(tool = TOOL, %error, "expression widget index error");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "expression widget data could not be read".into(),
    }
}

fn read_component(db: &Connection, kind: &str, id: &str) -> Result<Option<String>> {
    let raw: Option<Option<String>> = db
        .prepare_cached(COMPONENT)?
        .query_row((kind, id, MAX_COMPONENT_BYTES), |row| row.get(0))
        .optional()?;
    raw.map(|row| row.context("expression widget component exceeds its size limit"))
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
                        "one complete expression widget row at offset {offset} exceeds the response size limit"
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
                {"egg": {"id": "egg", "lfq": "3858948", "stages": [{"order": 15}]}}
            ]
        }"#;
        let labels = HashMap::from([
            ("larva".into(), "larva L1".into()),
            ("egg".into(), "egg".into()),
        ]);
        let rows = proteome_rows(data, &labels).unwrap();
        assert_eq!(rows[0]["lfq"], "3858948");
        assert_eq!(rows[0]["plot_value"], 3.86);
        assert_eq!(rows[0]["at_or_below_detection_limit"], true);
        assert_eq!(rows[1]["label"], "larva L1");
        assert_eq!(rows[1]["plot_value"], 101.0);
    }
}
