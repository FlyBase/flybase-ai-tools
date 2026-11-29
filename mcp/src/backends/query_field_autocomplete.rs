//! Read the native ordinary QueryBuilder HTML suggestions from sealed release data.
use super::{
    query_field_values::FIELD_CATALOG_JSON,
    query_records::TOOL,
    quicksearch_suggestions::{
        DELIMITERS, FIELD_PREFIX, MAX_OFFSET_BYTES, MAX_SUGGESTIONS, add_candidate, columns,
        next_unvisited_line, offset_list, starts_lowercase,
    },
};
use crate::{
    error::{ToolError, ToolResult},
    limits::POOL_WAIT,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path, sync::Arc};
use tokio::sync::Mutex;

const FIELDS: &str = include_str!("../../data/query_field_autocomplete_fields.txt");
const MAX_RAW_BYTES: i64 = 12 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) struct QueryFieldAutocomplete {
    db: Arc<Mutex<Connection>>,
}

#[derive(Default)]
pub(crate) struct Suggestions {
    pub(crate) values: Vec<String>,
    pub(crate) source_truncated: bool,
}

impl QueryFieldAutocomplete {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        ensure!(
            path.metadata()?.len() <= MAX_IMAGE_BYTES,
            "QueryBuilder autocomplete index exceeds its size limit"
        );
        let db = super::sealed_sqlite::open(path)?;
        db.pragma_update(None, "query_only", true)?;
        let metadata = |key: &str| {
            db.query_row("SELECT value FROM metadata WHERE key=?", [key], |row| {
                row.get::<_, String>(0)
            })
        };
        for (key, value) in [
            ("schema", "1"),
            ("release", release),
            ("scope", "website-querybuilder-autocomplete"),
            ("complete", "true"),
            ("lookup_key_bytes", "12"),
        ] {
            ensure!(
                metadata(key)? == value,
                "incompatible QueryBuilder autocomplete index {key}"
            );
        }
        ensure!(
            metadata("field_catalog_sha256")?
                == format!("{:x}", Sha256::digest(FIELD_CATALOG_JSON.as_bytes())),
            "incompatible QueryBuilder autocomplete field catalog"
        );
        let total: i64 = db.query_row("SELECT count(*) FROM dictionaries", [], |row| row.get(0))?;
        ensure!(
            total == FIELDS.lines().count() as i64
                && metadata("dictionary_count")?.parse::<i64>()? == total,
            "incomplete QueryBuilder autocomplete dictionaries"
        );

        let mut count = 0i64;
        for field in FIELDS.lines() {
            let mut statement = db.prepare_cached(
                "SELECT id, raw, offset_count FROM dictionaries
                 WHERE name=? AND typeof(raw)='blob' AND length(raw) BETWEEN 1 AND ?",
            )?;
            let mut rows = statement.query(params![field, MAX_RAW_BYTES])?;
            let row = rows.next()?.ok_or_else(|| {
                anyhow::anyhow!("missing QueryBuilder autocomplete source {field}")
            })?;
            std::str::from_utf8(row.get_ref(1)?.as_blob()?)?;
            let id: i64 = row.get(0)?;
            let declared: i64 = row.get(2)?;
            let actual: i64 = db.query_row(
                "SELECT count(*) FROM offsets WHERE dictionary_id=?",
                [id],
                |row| row.get(0),
            )?;
            ensure!(
                declared > 0 && declared == actual,
                "incomplete QueryBuilder autocomplete offsets for {field}"
            );
            count += actual;
        }
        let (stored, valid): (i64, i64) = db.query_row(
            "SELECT count(*),count(*) FILTER (
                WHERE typeof(key)='blob' AND length(key) BETWEEN 1 AND 15
                  AND typeof(value)='blob' AND length(value) BETWEEN 1 AND ?
              ) FROM offsets",
            [MAX_OFFSET_BYTES],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        ensure!(
            count == stored && count == valid && metadata("offset_count")?.parse::<i64>()? == count,
            "incomplete QueryBuilder autocomplete offset catalog"
        );
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
        })
    }

    pub(crate) fn supports(&self, field: &str) -> bool {
        FIELDS.lines().any(|entry| entry == field)
    }

    pub(crate) async fn lookup(&self, field: String, context: String) -> ToolResult<Suggestions> {
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(|_| unavailable("QueryBuilder autocomplete reader busy; retry shortly"))?;
        tokio::task::spawn_blocking(move || find(&db, &field, &context))
            .await
            .map_err(|_| unavailable("QueryBuilder autocomplete did not finish"))?
            .map_err(|_| unavailable("could not read the QueryBuilder autocomplete index"))
    }
}

fn unavailable(message: &str) -> ToolError {
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: message.into(),
    }
}

fn checked_offset(raw: &str, offset: &str) -> Result<usize> {
    ensure!(
        !offset.is_empty() && offset.bytes().all(|byte| byte.is_ascii_digit()),
        "invalid QueryBuilder autocomplete offset"
    );
    let offset = offset.parse::<usize>()?;
    ensure!(
        offset < raw.len() && (offset == 0 || raw.as_bytes()[offset - 1] == b'\n'),
        "QueryBuilder autocomplete offset does not begin a source row"
    );
    Ok(offset)
}

fn find(db: &Connection, field: &str, query: &str) -> Result<Suggestions> {
    let mut result = Suggestions::default();
    if query == "0" {
        return Ok(result);
    }
    let query = FIELD_PREFIX.replace(query, "");
    if query.trim().is_empty() {
        return Ok(result);
    }
    let mut statement = db.prepare_cached("SELECT id,raw FROM dictionaries WHERE name=?")?;
    let mut rows = statement.query([field])?;
    let row = rows
        .next()?
        .ok_or_else(|| anyhow::anyhow!("missing QueryBuilder autocomplete dictionary"))?;
    let id: i64 = row.get(0)?;
    let raw = std::str::from_utf8(row.get_ref(1)?.as_blob()?)?;
    let context = query.strip_suffix('*').unwrap_or(&query).to_lowercase();
    let mut seen = HashSet::new();
    if context.trim().is_empty() {
        for line in raw.split_terminator('\n') {
            if result.values.len() == MAX_SUGGESTIONS {
                result.source_truncated = true;
                break;
            }
            add_candidate(columns(line).0, &mut seen, &mut result.values)?;
        }
        return Ok(result);
    }

    // The HTML caller starts at the first matching byte-offset block and
    // tests the display column. The JSON caller uses a raw leading scan.
    let mut visited = vec![false; raw.len()];
    if let Some(list) = offset_list(db, id, "", &context)? {
        for offset in std::str::from_utf8(&list)?.split('\t') {
            let mut start = checked_offset(raw, offset)?;
            while start < raw.len() {
                if result.values.len() == MAX_SUGGESTIONS {
                    result.source_truncated = true;
                    return Ok(result);
                }
                let Some(line) = next_unvisited_line(raw, &mut visited, &mut start) else {
                    break;
                };
                let (value, visible) = columns(line);
                if starts_lowercase(visible, &context) {
                    add_candidate(value, &mut seen, &mut result.values)?;
                }
            }
        }
        visited.fill(false);
    }

    for delimiter in DELIMITERS {
        let Some(list) = offset_list(db, id, delimiter, &context)? else {
            continue;
        };
        for offset in std::str::from_utf8(&list)?.split('\t') {
            if result.values.len() == MAX_SUGGESTIONS {
                result.source_truncated = true;
                return Ok(result);
            }
            let mut start = checked_offset(raw, offset)?;
            while result.values.len() < MAX_SUGGESTIONS {
                let Some(line) = next_unvisited_line(raw, &mut visited, &mut start) else {
                    break;
                };
                let (value, visible) = columns(line);
                let lower = visible.to_lowercase();
                let Some(position) = lower.find(&context).filter(|position| *position > 0) else {
                    break;
                };
                if b" :{[(})]\\-".contains(&lower.as_bytes()[position - 1]) {
                    let choice = if line.contains('\t') {
                        std::borrow::Cow::Borrowed(value)
                    } else {
                        percent_encoding::percent_decode_str(value).decode_utf8()?
                    };
                    add_candidate(&choice, &mut seen, &mut result.values)?;
                }
            }
        }
    }
    Ok(result)
}
