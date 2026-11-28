//! Pageable curated expression records from the released gene reports.
use crate::{
    error::{ToolError, ToolResult},
    limits::{MAX_JSON_BYTES, POOL_WAIT},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use tokio::sync::Mutex;

const TOOL: &str = "get_report";
const COVERED: &str = "SELECT EXISTS(SELECT 1 FROM genes WHERE gene_id = ?1)";
const PAGE: &str =
    "SELECT ordinal, CASE WHEN length(CAST(row_json AS BLOB)) <= ?4 THEN row_json END
    FROM expression WHERE gene_id = ?1 AND ordinal >= ?2 ORDER BY ordinal LIMIT ?3";

#[derive(Clone)]
pub(crate) struct CuratedExpression {
    db: Arc<Mutex<Connection>>,
}

impl CuratedExpression {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        for (key, expected) in [
            ("schema_version", "1"),
            ("release", release),
            ("complete", "true"),
        ] {
            let actual: String =
                db.query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
                    row.get(0)
                })?;
            ensure!(actual == expected, "incompatible curated expression {key}");
        }
        db.prepare_cached(COVERED)?;
        db.prepare_cached(PAGE)?;
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
        })
    }

    pub(crate) async fn page(&self, id: String, limit: i64, offset: i64) -> ToolResult<Value> {
        // Acquire before spawning. If a caller disconnects, its blocking reader
        // continues to own the connection until this bounded page completes.
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(|_| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "curated expression reader busy; try again shortly".into(),
            })?;
        tokio::task::spawn_blocking(move || read_page(&db, &id, limit, offset))
            .await
            .map_err(backend_error)?
    }
}

fn backend_error(error: impl std::fmt::Display) -> ToolError {
    tracing::error!(tool = TOOL, %error, "curated expression index error");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "curated expression data could not be read".into(),
    }
}

fn read_page(db: &Connection, id: &str, limit: i64, offset: i64) -> ToolResult<Value> {
    let covered: bool = db
        .prepare_cached(COVERED)
        .map_err(backend_error)?
        .query_row([id], |row| row.get(0))
        .map_err(backend_error)?;
    if !covered {
        return Err(ToolError::BackendUnavailable {
            tool: TOOL,
            message: format!("the released gene report index does not cover {id}"),
        });
    }
    let mut stmt = db.prepare_cached(PAGE).map_err(backend_error)?;
    let mut rows = stmt
        .query(params![id, offset, limit + 1, MAX_JSON_BYTES as i64])
        .map_err(backend_error)?;
    let mut items = Vec::new();
    let mut bytes = 0;
    let mut has_more = false;
    while let Some(row) = rows.next().map_err(backend_error)? {
        let ordinal: i64 = row.get(0).map_err(backend_error)?;
        if ordinal != offset + items.len() as i64 {
            return Err(backend_error("noncontiguous observation ordinals"));
        }
        if items.len() as i64 == limit {
            has_more = true;
            break;
        }
        let raw: Option<String> = row.get(1).map_err(backend_error)?;
        let Some(raw) = raw.filter(|s| s.len() <= MAX_JSON_BYTES - bytes) else {
            if items.is_empty() {
                return Err(ToolError::LimitExceeded {
                    tool: TOOL,
                    message: format!(
                        "one complete expression row at offset {offset} exceeds the response size limit"
                    ),
                });
            }
            has_more = true;
            break;
        };
        bytes += raw.len();
        let record: Value = serde_json::from_str(&raw).map_err(backend_error)?;
        if !record.is_object() {
            return Err(backend_error("expected an expression row object"));
        }
        items.push(record);
    }
    let count = items.len();
    Ok(
        json!({ "items":items, "count_shown": count, "has_more":has_more,
        "next_offset":has_more.then_some(offset+count as i64) }),
    )
}
