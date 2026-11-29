//! Read the release snapshot of original QueryBuilder dropdown values.
use super::query_records::TOOL;
use crate::{
    error::{ToolError, ToolResult},
    limits::POOL_WAIT,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, sync::Arc};
use tokio::sync::Mutex;

const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
pub(crate) const FIELD_CATALOG_JSON: &str = include_str!("../../data/query_field_catalog.json");

pub(crate) struct QueryFieldValues {
    db: Arc<Mutex<Connection>>,
    menus: BTreeMap<String, BTreeMap<String, Menu>>,
}

pub(crate) struct Menu {
    pub(crate) choice_count: i64,
    pub(crate) source_total: i64,
}

#[derive(Serialize)]
pub(crate) struct Choice {
    value: String,
    occurrences: i64,
}

impl QueryFieldValues {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        ensure!(
            path.metadata()?.len() <= MAX_IMAGE_BYTES,
            "QueryBuilder popup index exceeds its size limit"
        );
        let db = super::sealed_sqlite::open(path)?;
        db.pragma_update(None, "query_only", true)?;
        let metadata = |key: &str| {
            db.query_row("SELECT value FROM metadata WHERE key=?", [key], |row| {
                row.get::<_, String>(0)
            })
        };
        ensure!(
            metadata("schema")? == "1"
                && metadata("release")? == release
                && metadata("scope")? == "website-querybuilder-popups"
                && metadata("complete")? == "true"
                && metadata("field_catalog_sha256")?
                    == format!("{:x}", Sha256::digest(FIELD_CATALOG_JSON.as_bytes())),
            "incompatible QueryBuilder popup release or field catalog"
        );
        let mut menus: BTreeMap<String, BTreeMap<String, Menu>> = BTreeMap::new();
        let mut menu_count = 0i64;
        let mut choice_count = 0i64;
        {
            let mut statement = db.prepare(
                "SELECT m.dataset,m.field,m.choice_count,m.source_total,
                        count(c.ordinal),min(c.ordinal),max(c.ordinal)
                 FROM menus m LEFT JOIN choices c USING (dataset,field)
                 GROUP BY m.dataset,m.field",
            )?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let dataset: String = row.get(0)?;
                let field: String = row.get(1)?;
                let count: i64 = row.get(2)?;
                let total: i64 = row.get(3)?;
                let actual: i64 = row.get(4)?;
                let first: Option<i64> = row.get(5)?;
                let last: Option<i64> = row.get(6)?;
                ensure!(
                    count > 0
                        && count <= total
                        && actual == count
                        && first == Some(0)
                        && last == Some(count - 1),
                    "invalid QueryBuilder popup choices for {dataset} {field}"
                );
                menu_count += 1;
                choice_count += count;
                menus.entry(dataset).or_default().insert(
                    field,
                    Menu {
                        choice_count: count,
                        source_total: total,
                    },
                );
            }
        }
        let stored: i64 = db.query_row("SELECT count(*) FROM choices", [], |row| row.get(0))?;
        ensure!(
            menu_count > 0
                && metadata("menu_count")?.parse::<i64>()? == menu_count
                && metadata("choice_count")?.parse::<i64>()? == choice_count
                && choice_count == stored,
            "incomplete QueryBuilder popup index"
        );
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            menus,
        })
    }

    pub(crate) fn menu(&self, dataset: &str, field: &str) -> Option<&Menu> {
        self.menus.get(dataset)?.get(field)
    }

    pub(crate) async fn page(
        &self,
        dataset: String,
        field: String,
        offset: i64,
        limit: i64,
    ) -> ToolResult<Vec<Choice>> {
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(|_| unavailable("QueryBuilder popup reader busy; retry shortly"))?;
        tokio::task::spawn_blocking(move || -> rusqlite::Result<Vec<Choice>> {
            let mut statement = db.prepare_cached(
                "SELECT value,occurrences FROM choices
                 WHERE dataset=? AND field=? AND ordinal>=?
                 ORDER BY ordinal LIMIT ?",
            )?;
            statement
                .query_map(params![dataset, field, offset, limit], |row| {
                    Ok(Choice {
                        value: row.get(0)?,
                        occurrences: row.get(1)?,
                    })
                })?
                .collect()
        })
        .await
        .map_err(|_| unavailable("QueryBuilder popup lookup did not finish"))?
        .map_err(|_| unavailable("could not read the QueryBuilder popup index"))
    }
}

fn unavailable(message: &str) -> ToolError {
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: message.into(),
    }
}
