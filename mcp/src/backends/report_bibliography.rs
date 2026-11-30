//! Grouped citations and representative lists from the released report bibliography.
use crate::{
    error::{ToolError, ToolResult},
    limits::{MAX_JSON_BYTES, POOL_WAIT},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, sync::Arc};
use tokio::sync::Mutex;

const TOOL: &str = "get_report";
const OWNER: &str =
    "SELECT b.id, CASE WHEN length(CAST(b.groups_json AS BLOB)) <= 8192 THEN b.groups_json END
    FROM owners o JOIN bundles b ON b.id=o.bundle WHERE o.owner=?1";
const PAGE: &str =
    "SELECT m.ordinal, CASE WHEN length(CAST(c.row_json AS BLOB)) <= ?5 THEN c.row_json END
    FROM members m JOIN citations c ON c.id=m.citation
    WHERE m.bundle=?1 AND m.group_name=?2 AND m.ordinal>=?3 ORDER BY m.ordinal LIMIT ?4";
const BASE_ARCHIVES: [&str; 5] = ["FBba", "FBgn", "FBlc", "FBpp", "FBtr"];
const EXTRA_ARCHIVES: [&str; 14] = [
    "FBab", "FBal", "FBch", "FBcl", "FBco", "FBgg", "FBhh", "FBsf", "FBsn", "FBtc", "FBte", "FBti",
    "FBto", "FBtp",
];

#[derive(Clone)]
pub(crate) struct ReportBibliography {
    db: Arc<Mutex<Connection>>,
    classes: Arc<BTreeSet<String>>,
}

#[derive(Serialize, Deserialize)]
struct Group {
    name: String,
    label: String,
    count: u32,
}

impl ReportBibliography {
    pub(crate) fn supports(&self, id: &str) -> bool {
        id.get(..4)
            .is_some_and(|prefix| self.classes.contains(prefix))
    }

    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        for (key, expected) in [
            ("release", release),
            ("schema_version", "1"),
            ("complete", "true"),
        ] {
            let value: String =
                db.query_row("SELECT value FROM metadata WHERE key=?1", [key], |r| {
                    r.get(0)
                })?;
            ensure!(value == expected, "incompatible bibliography {key}");
        }
        let raw: String =
            db.query_row("SELECT value FROM metadata WHERE key='sources'", [], |r| {
                r.get(0)
            })?;
        let classes: std::collections::BTreeMap<String, Value> = serde_json::from_str(&raw)?;
        ensure!(
            BASE_ARCHIVES.iter().all(|c| classes.contains_key(*c))
                && classes
                    .keys()
                    .all(|c| BASE_ARCHIVES.contains(&c.as_str())
                        || EXTRA_ARCHIVES.contains(&c.as_str())),
            "incomplete bibliography classes"
        );
        db.prepare_cached(OWNER)?;
        db.prepare_cached(PAGE)?;
        let mut supported: BTreeSet<String> = BASE_ARCHIVES.into_iter().map(String::from).collect();
        for archive in classes
            .keys()
            .filter(|c| EXTRA_ARCHIVES.contains(&c.as_str()))
        {
            let candidates: &[&str] = if archive == "FBtp" {
                &["FBtp", "FBmc", "FBms"]
            } else {
                &[archive.as_str()]
            };
            for prefix in candidates {
                // Stable IDs have decimal suffixes. This is a bounded primary-key range lookup.
                let present: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM owners WHERE owner>=?1 AND owner<?2)",
                    params![format!("{prefix}0"), format!("{prefix}:")],
                    |r| r.get(0),
                )?;
                if present {
                    supported.insert((*prefix).to_owned());
                }
            }
        }
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            classes: Arc::new(supported),
        })
    }

    pub(crate) async fn page(
        &self,
        owner: String,
        group: String,
        offset: i64,
        limit: i64,
    ) -> ToolResult<Value> {
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(|_| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "bibliography reader busy; try again shortly".into(),
            })?;
        tokio::task::spawn_blocking(move || read_page(&db, &owner, &group, offset, limit))
            .await
            .map_err(unavailable)?
    }
}

fn unavailable(error: impl std::fmt::Display) -> ToolError {
    tracing::error!(tool=TOOL, %error, "release bibliography error");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "the released report bibliography could not be read".into(),
    }
}

fn read_page(
    db: &Connection,
    owner: &str,
    group: &str,
    offset: i64,
    limit: i64,
) -> ToolResult<Value> {
    let record: Option<(i64, String)> = db
        .prepare_cached(OWNER)
        .map_err(unavailable)?
        .query_row([owner], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(unavailable)?;
    let (bundle, categories) = record.ok_or_else(|| ToolError::BackendUnavailable {
        tool: TOOL,
        message: format!("the release bibliography does not cover {owner}"),
    })?;
    let groups: Vec<Group> = serde_json::from_str(&categories).map_err(unavailable)?;
    let total = groups
        .iter()
        .find(|g| g.name == group)
        .map(|g| i64::from(g.count))
        .ok_or_else(|| ToolError::InvalidInput {
            tool: TOOL,
            arg: "bibliography_group",
            message: format!(
                "unknown publication group for {owner}; omit bibliography_group to list its groups"
            ),
        })?;
    let expected = (total - offset).clamp(0, limit);
    let mut stmt = db.prepare_cached(PAGE).map_err(unavailable)?;
    let mut rows = stmt
        .query(params![
            bundle,
            group,
            offset,
            expected,
            MAX_JSON_BYTES as i64
        ])
        .map_err(unavailable)?;
    let mut items = Vec::new();
    let mut remaining = MAX_JSON_BYTES;
    for index in 0..expected {
        let row = rows
            .next()
            .map_err(unavailable)?
            .ok_or_else(|| unavailable("missing bibliography row"))?;
        let ordinal: i64 = row.get(0).map_err(unavailable)?;
        if ordinal != offset + index {
            return Err(unavailable("noncontiguous bibliography ordinals"));
        }
        let value: Option<String> = row.get(1).map_err(unavailable)?;
        let Some(value) = value.filter(|v| v.len() <= remaining) else {
            if items.is_empty() {
                return Err(ToolError::LimitExceeded {
                    tool: TOOL,
                    message: format!(
                        "one complete bibliography row at offset {offset} exceeds the response size limit"
                    ),
                });
            }
            break;
        };
        remaining -= value.len();
        items.push(serde_json::from_str::<Value>(&value).map_err(unavailable)?);
    }
    let count = items.len() as i64;
    let website_initial_group = if groups
        .iter()
        .any(|g| g.name == "representative" && g.count > 0)
    {
        "representative"
    } else {
        "all"
    };
    let next = offset + count;
    Ok(
        json!({"groups":groups,"website_initial_group":website_initial_group,"group":group,"total":total,"items":items,"count_shown":count,
              "has_more":next<total,"next_offset":(next<total).then_some(next)}),
    )
}
