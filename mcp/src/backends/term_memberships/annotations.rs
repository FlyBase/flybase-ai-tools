use super::{TERM_EXISTS, TermMemberships};
use crate::error::{ToolError, ToolResult};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

const TOOL: &str = "get_term";

const GROUPS: &str = "
    select g.key, g.field, g.parts, g.class_counts
    from annotation_terms t join annotation_groups g on g.key=t.key
    where t.term=?1 and t.kind=?2 order by t.key limit ?3 offset ?4";
const GROUP_COUNT: &str = "select count(*) from annotation_terms where term=?1 and kind=?2";
const RECORDS: &str = "
    select length(records)/width, width, substr(records, ?4*width+1, ?5*width)
    from annotation_records r
    where r.key=?2 and r.class=?3
      and exists (select 1 from annotation_terms t where t.term=?1 and t.key=r.key)";

#[derive(Serialize)]
pub(crate) struct AnnotationGroup {
    pub annotation_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub parts: Vec<Value>,
    pub record_counts: BTreeMap<String, u32>,
}

pub(super) fn check_schema(db: &rusqlite::Connection) -> anyhow::Result<()> {
    db.prepare(GROUPS)?;
    db.prepare(GROUP_COUNT)?;
    db.prepare(RECORDS)?;
    Ok(())
}

impl TermMemberships {
    fn annotation_index(&self) -> ToolResult<std::sync::MutexGuard<'_, rusqlite::Connection>> {
        if !self.annotations {
            return Err(ToolError::BackendUnavailable {
                tool: TOOL,
                message: "the installed term membership index lacks annotation statements".into(),
            });
        }
        self.db.lock().map_err(backend)
    }

    pub(crate) fn annotation_groups(
        &self,
        term: &str,
        kind: &str,
        limit: i64,
        offset: i64,
    ) -> ToolResult<(i64, Vec<AnnotationGroup>)> {
        let db = self.annotation_index()?;
        let known: bool = db
            .query_row(TERM_EXISTS, [term], |row| row.get(0))
            .map_err(backend)?;
        let total: i64 = db
            .query_row(GROUP_COUNT, [term, kind], |row| row.get(0))
            .map_err(backend)?;
        if !known && total == 0 {
            let indexed: bool = db
                .query_row(
                    "select exists(select 1 from annotation_terms where term=?1)",
                    [term],
                    |row| row.get(0),
                )
                .map_err(backend)?;
            if !indexed {
                return Err(ToolError::NotFound {
                    tool: TOOL,
                    message: format!(
                        "{term} is absent from the published term and annotation indexes"
                    ),
                });
            }
        }
        let mut select = db.prepare_cached(GROUPS).map_err(backend)?;
        let mut rows = select
            .query(params![term, kind, limit, offset])
            .map_err(backend)?;
        let mut groups = Vec::new();
        while let Some(row) = rows.next().map_err(backend)? {
            let parts: String = row.get(2).map_err(backend)?;
            let counts: String = row.get(3).map_err(backend)?;
            groups.push(AnnotationGroup {
                annotation_key: row.get(0).map_err(backend)?,
                field: row.get(1).map_err(backend)?,
                parts: serde_json::from_str(&parts).map_err(backend)?,
                record_counts: serde_json::from_str(&counts).map_err(backend)?,
            });
        }
        Ok((total, groups))
    }

    pub(crate) fn annotation_records(
        &self,
        term: &str,
        key: &str,
        class: &str,
        limit: i64,
        offset: i64,
    ) -> ToolResult<(i64, Vec<String>)> {
        let db = self.annotation_index()?;
        let (total, width, bytes): (i64, u8, Vec<u8>) = db
            .query_row(RECORDS, params![term, key, class, offset, limit], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()
            .map_err(backend)?
            .ok_or_else(|| ToolError::NotFound {
                tool: TOOL,
                message: "no records for this annotation_key, record_class and term combination; use the keys and class codes returned by direct_fields or statements".into(),
            })?;
        let width = usize::from(width);
        if !(5..=16).contains(&width) || !bytes.len().is_multiple_of(width) {
            return Err(backend("invalid packed annotation records"));
        }
        let ids = bytes
            .chunks_exact(width)
            .map(|part| String::from_utf8(part.to_vec()).map_err(backend))
            .collect::<ToolResult<_>>()?;
        Ok((total, ids))
    }
}

fn backend(error: impl std::fmt::Debug) -> ToolError {
    tracing::error!(tool = TOOL, ?error, "published annotation lookup failed");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "published annotations temporarily unavailable".into(),
    }
}
