//! Read the release's jointly matched expression coordinates and typed allele edges.
use crate::{
    error::{ToolError, ToolResult},
    limits::{MAX_JSON_BYTES, POOL_WAIT},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, OwnedSemaphorePermit};

pub(crate) const TOOL: &str = "find_expression_tools";

#[derive(
    Clone, Copy, Debug, Default, serde::Deserialize, serde::Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum View {
    /// Distinct associated alleles.
    #[default]
    Alleles,
    /// Cited observations on the original insertion or construct.
    Observations,
    /// Curated split-system combinations and the particular component alleles that matched.
    SplitSystemCombinations,
}

const MATCHED: &str = "
with matched as materialized (
  select c.pattern from json_each(?1) wanted cross join coordinates c
  where c.position=json_extract(wanted.value,'$[0]') and c.term=json_extract(wanted.value,'$[1]')
  group by c.pattern having count(*)=json_array_length(?1)
), links as materialized (
  select o.pattern,o.owner,a.allele from matched m cross join owners o cross join alleles a
  where o.pattern=m.pattern and a.owner=o.owner
)";
const ALLELES: &str = "
select json_object('allele_id',allele,'source_record_count',count(distinct owner))
from links where ?2 is null or allele=?2 group by allele order by allele limit ?3 offset ?4";
const COMBINATIONS: &str = "
, hits as (select distinct allele from links), components_hit as (
 select distinct c.combination,c.allele from hits h cross join components c where c.allele=h.allele)
select json_object('combination_id',combination,'matching_component_ids',json_group_array(allele order by allele),
 'component_ids',json((select json_group_array(c.allele order by c.allele) from components c where c.combination=h.combination)))
from components_hit h group by combination having ?2 is null or max(h.allele = ?2) order by combination limit ?3 offset ?4";
const OBSERVATIONS: &str = "
, source as (select distinct pattern,owner from links where ?2 is null or allele=?2),
page as materialized (
    select o.pattern,o.owner,o.body from source cross join observations o
    where o.pattern=source.pattern and o.owner=source.owner
    order by o.pattern,o.owner,o.body limit ?3 offset ?4)
select json_set(o.body,'$.associated_allele_ids',
   json((select json_group_array(a.allele order by a.allele) from alleles a where a.owner=o.owner)))
from page o order by o.pattern,o.owner,o.body";

pub(crate) struct ExpressionTools(Arc<Mutex<Connection>>);

impl ExpressionTools {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        for (key, expected) in [("schema", "1"), ("release", release), ("complete", "true")] {
            let actual: String =
                db.query_row("select value from metadata where key=?", [key], |r| {
                    r.get(0)
                })?;
            ensure!(
                actual == expected,
                "incompatible expression tool index {key}"
            );
        }
        for tail in [ALLELES, COMBINATIONS, OBSERVATIONS] {
            db.prepare(&(MATCHED.to_owned() + tail))?;
        }
        Ok(Self(Arc::new(Mutex::new(db))))
    }

    pub(crate) async fn page(
        &self,
        terms: Vec<(u8, String)>,
        view: View,
        allele: Option<String>,
        limit: usize,
        offset: u32,
        permit: OwnedSemaphorePermit,
    ) -> ToolResult<Value> {
        let mut db = tokio::time::timeout(POOL_WAIT, self.0.clone().lock_owned())
            .await
            .map_err(|_| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "expression tool reader busy; retry shortly".into(),
            })?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let deadline = Instant::now() + Duration::from_secs(3);
            with_deadline(&mut db, deadline, |db| {
                read_page(db, terms, view, allele, limit, offset)
            })
        })
        .await
        .map_err(backend)?
    }
}

fn with_deadline<T>(
    db: &mut Connection,
    deadline: Instant,
    operation: impl FnOnce(&Connection) -> ToolResult<T>,
) -> ToolResult<T> {
    db.progress_handler(10_000, Some(move || Instant::now() >= deadline))
        .map_err(backend)?;
    let output = operation(db);
    db.progress_handler(0, None::<fn() -> bool>)
        .map_err(backend)?;
    output
}

fn read_page(
    db: &Connection,
    terms: Vec<(u8, String)>,
    view: View,
    allele: Option<String>,
    limit: usize,
    offset: u32,
) -> ToolResult<Value> {
    let tail = match view {
        View::Alleles => ALLELES,
        View::Observations => OBSERVATIONS,
        View::SplitSystemCombinations => COMBINATIONS,
    };
    let mut stmt = db
        .prepare_cached(&(MATCHED.to_owned() + tail))
        .map_err(backend)?;
    let mut rows = stmt
        .query(params![
            json!(terms).to_string(),
            allele,
            limit as i64 + 1,
            offset
        ])
        .map_err(backend)?;
    let mut items = Vec::new();
    let mut has_more = false;
    // Reserve space for the envelope and page metadata. Count each complete row
    // before admitting it, so next_offset always points at the first omitted row.
    let budget = MAX_JSON_BYTES - 4096;
    let mut bytes = 0;
    while let Some(row) = rows.next().map_err(backend)? {
        let raw: String = row.get(0).map_err(backend)?;
        if raw.len() + 1 > budget {
            return Err(backend("oversize expression tool row"));
        }
        if items.len() == limit || bytes + raw.len() + 1 > budget {
            has_more = true;
            break;
        }
        bytes += raw.len() + 1;
        items.push(serde_json::from_str::<Value>(&raw).map_err(backend)?);
    }
    let next_offset = has_more.then_some(u64::from(offset) + items.len() as u64);
    Ok(
        json!({"result_type": view, "items": items, "count_shown": items.len(),
              "has_more": has_more, "next_offset": next_offset}),
    )
}

fn backend(error: impl std::fmt::Display) -> ToolError {
    tracing::error!(%error,tool=TOOL,"expression tool index read failed");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "the released expression tool index could not be read".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_reader_can_serve_the_next_query() {
        let mut db = Connection::open_in_memory().unwrap();
        let work = |db: &Connection| {
            db.query_row(
            "with recursive x(n) as (values(0) union all select n+1 from x where n<20000) select max(n) from x",
            [], |r| r.get::<_, i32>(0)).map_err(backend)
        };
        assert!(with_deadline(&mut db, Instant::now(), work).is_err());
        assert_eq!(work(&db).unwrap(), 20000);
    }
}
