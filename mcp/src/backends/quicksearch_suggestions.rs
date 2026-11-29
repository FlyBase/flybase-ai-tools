//! Read the release-projected QuickSearch autocomplete dictionaries.
use crate::{
    error::{ToolError, ToolResult},
    limits::POOL_WAIT,
};
use anyhow::{Result, ensure};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, LazyLock},
};
use tokio::sync::Mutex;

pub(crate) const TOOL: &str = "quick_search_suggestions";
pub(crate) const MAX_SUGGESTIONS: usize = 22;
const MAX_DICTIONARY_BYTES: i64 = 8 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 192 * 1024 * 1024;
const MAX_VALUE_BYTES: usize = 4096;
pub(super) const MAX_OFFSET_BYTES: i64 = 1024 * 1024;
const KEY_BYTES: usize = 12;
const WIRE_KEY_BYTES: usize = KEY_BYTES + 3;
pub(super) const DELIMITERS: &[&str] = &[
    "\\--", "{--", "(--", "[--", ":--", " --", "}--", ")--", "]--",
];
pub(super) static FIELD_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\|\s+\d\s+").expect("valid QuickSearch field prefix"));

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionScope {
    GeneSymbol,
    ProteinDomain,
    GoAll,
    GoMolecularFunction,
    GoBiologicalProcess,
    GoCellularComponent,
    ReferenceAuthor,
    ReferenceJournal,
    ReferenceType,
}

impl SuggestionScope {
    const ALL: [Self; 9] = [
        Self::GeneSymbol,
        Self::ProteinDomain,
        Self::GoAll,
        Self::GoMolecularFunction,
        Self::GoBiologicalProcess,
        Self::GoCellularComponent,
        Self::ReferenceAuthor,
        Self::ReferenceJournal,
        Self::ReferenceType,
    ];

    fn dictionary(self) -> String {
        let suffix = match self {
            Self::GeneSymbol => "fbgn-SYMBOL",
            Self::ProteinDomain => "fbgn-INTERPRO_DOMAINS",
            Self::GoAll => "cv-GO",
            Self::GoMolecularFunction => "cv-molecular_function",
            Self::GoBiologicalProcess => "cv-biological_process",
            Self::GoCellularComponent => "cv-cellular_component",
            Self::ReferenceAuthor => "fbrf-AUTHORS",
            Self::ReferenceJournal => "fbrf-PARENT_PUBLICATION_ABBREVIATION",
            Self::ReferenceType => "fbrf-PUBLICATION_TYPE",
        };
        format!("indices/FBSQLdicts/{suffix}.full.dict")
    }
}

pub(crate) struct QuickSearchSuggestions {
    db: Arc<Mutex<Connection>>,
}

impl QuickSearchSuggestions {
    pub(crate) fn load(path: &Path, release: &str) -> Result<Self> {
        ensure!(
            path.metadata()?.len() <= MAX_IMAGE_BYTES,
            "QuickSearch suggestion index exceeds its size limit"
        );
        let db = super::sealed_sqlite::open(path)?;
        let meta = |key: &str| -> rusqlite::Result<String> {
            db.query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
                row.get(0)
            })
        };
        for (key, expected) in [
            ("schema", "1"),
            ("release", release),
            ("scope", "quicksearch-suggestions"),
            ("complete", "true"),
            ("lookup_key_bytes", "12"),
        ] {
            ensure!(
                meta(key)? == expected,
                "incompatible QuickSearch suggestion index {key}"
            );
        }
        let expected_count = SuggestionScope::ALL.len() as i64;
        let actual_count: i64 =
            db.query_row("SELECT count(*) FROM dictionaries", [], |row| row.get(0))?;
        ensure!(
            meta("dictionary_count")?.parse::<i64>()? == expected_count
                && actual_count == expected_count,
            "incomplete QuickSearch suggestion catalog"
        );
        let mut total = 0i64;
        for scope in SuggestionScope::ALL {
            let name = scope.dictionary();
            let mut query = db.prepare_cached(
                "SELECT id, raw, offset_count FROM dictionaries WHERE name = ?1
                 AND typeof(raw) = 'blob' AND length(raw) BETWEEN 1 AND ?2",
            )?;
            let mut rows = query.query(params![name, MAX_DICTIONARY_BYTES])?;
            let row = rows.next()?.ok_or_else(|| {
                anyhow::anyhow!("invalid QuickSearch suggestion dictionary {name}")
            })?;
            std::str::from_utf8(row.get_ref(1)?.as_blob()?)?;
            let (id, declared): (i64, i64) = (row.get(0)?, row.get(2)?);
            let count: i64 = db.query_row(
                "SELECT count(*) FROM offsets WHERE dictionary_id = ?1",
                [id],
                |row| row.get(0),
            )?;
            ensure!(
                declared > 0 && declared == count,
                "incomplete QuickSearch suggestion dictionary {name}"
            );
            total = total
                .checked_add(count)
                .ok_or_else(|| anyhow::anyhow!("invalid QuickSearch suggestion count"))?;
        }
        let (all_offsets, valid_offsets): (i64, i64) = db.query_row(
            "SELECT count(*), count(*) FILTER (WHERE typeof(key) = 'blob' AND length(key) BETWEEN 1 AND ?1
             AND typeof(value) = 'blob' AND length(value) BETWEEN 1 AND ?2) FROM offsets",
            params![WIRE_KEY_BYTES as i64, MAX_OFFSET_BYTES],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        ensure!(
            meta("offset_count")?.parse::<i64>()? == total
                && all_offsets == total
                && valid_offsets == total,
            "incompatible QuickSearch suggestion offset count"
        );
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
        })
    }

    pub(crate) async fn lookup(
        &self,
        scope: SuggestionScope,
        query: String,
    ) -> ToolResult<Vec<String>> {
        let db = tokio::time::timeout(POOL_WAIT, self.db.clone().lock_owned())
            .await
            .map_err(|_| unavailable("QuickSearch suggestion reader busy; retry shortly"))?;
        tokio::task::spawn_blocking(move || {
            lookup(&db, &scope.dictionary(), &query)
                .map_err(|_| unavailable("could not read the QuickSearch suggestion index"))
        })
        .await
        .map_err(|_| unavailable("QuickSearch suggestion lookup did not finish"))?
    }
}

pub(crate) fn unavailable(message: &str) -> ToolError {
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: message.into(),
    }
}

pub(super) fn offset_list(
    db: &Connection,
    id: i64,
    prefix: &str,
    context: &str,
) -> Result<Option<Vec<u8>>> {
    let mut key = prefix.as_bytes().to_vec();
    key.extend_from_slice(&context.as_bytes()[..context.len().min(KEY_BYTES)]);
    let mut statement = db.prepare_cached(
        "SELECT CASE WHEN typeof(value) = 'blob' AND length(value) BETWEEN 1 AND ?3 THEN value END
         FROM offsets WHERE dictionary_id = ?1 AND key = ?2",
    )?;
    while key.len() > prefix.len() {
        let value: Option<Option<Vec<u8>>> = statement
            .query_row(params![id, key, MAX_OFFSET_BYTES], |row| row.get(0))
            .optional()?;
        if let Some(value) = value {
            return Ok(Some(value.ok_or_else(|| {
                anyhow::anyhow!("invalid suggestion offset list")
            })?));
        }
        key.pop();
    }
    Ok(None)
}

pub(super) fn columns(line: &str) -> (&str, &str) {
    let mut parts = line.split('\t');
    let value = parts.next().unwrap_or_default();
    (value, parts.next().unwrap_or(value))
}

pub(super) fn starts_lowercase(value: &str, lower: &str) -> bool {
    if lower.is_ascii() {
        let prefix = &value.as_bytes()[..value.len().min(lower.len())];
        if prefix.is_ascii() {
            return prefix.eq_ignore_ascii_case(lower.as_bytes());
        }
    }
    value.to_lowercase().starts_with(lower)
}

pub(super) fn add_candidate(
    value: &str,
    seen: &mut HashSet<String>,
    suggestions: &mut Vec<String>,
) -> Result<()> {
    ensure!(
        value.len() <= MAX_VALUE_BYTES,
        "QuickSearch suggestion exceeds its size limit"
    );
    if seen.insert(value.to_owned()) {
        suggestions.push(value.to_owned());
    }
    Ok(())
}

pub(super) fn next_unvisited_line<'a>(
    raw: &'a str,
    visited: &mut [bool],
    start: &mut usize,
) -> Option<&'a str> {
    // Check the marker before looking for the newline of an overlapping row.
    if std::mem::replace(visited.get_mut(*start)?, true) {
        return None;
    }
    let tail = &raw[*start..];
    let line = tail.split_once('\n').map_or(tail, |(line, _)| line);
    *start += line.len() + 1;
    Some(line)
}

fn lookup(db: &Connection, name: &str, query: &str) -> Result<Vec<String>> {
    if query == "0" {
        return Ok(Vec::new());
    }
    let query = FIELD_PREFIX.replace(query, "");
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut statement = db.prepare_cached("SELECT id, raw FROM dictionaries WHERE name = ?1")?;
    let mut rows = statement.query([name])?;
    let row = rows
        .next()?
        .ok_or_else(|| anyhow::anyhow!("missing QuickSearch suggestion dictionary"))?;
    let id: i64 = row.get(0)?;
    let raw = std::str::from_utf8(row.get_ref(1)?.as_blob()?)?;
    let context = query.strip_suffix('*').unwrap_or(&query).to_lowercase();
    let mut suggestions = Vec::new();
    let mut seen = HashSet::new();

    if context.trim().is_empty() {
        for line in raw.split_terminator('\n') {
            add_candidate(columns(line).0, &mut seen, &mut suggestions)?;
            if suggestions.len() == MAX_SUGGESTIONS {
                break;
            }
        }
        return Ok(suggestions);
    }

    // Preserve the website's limit on raw leading rows before visible-column
    // matching and deduplication. Delimiter-offset matches follow in site order.
    for line in raw
        .split_terminator('\n')
        .filter(|line| starts_lowercase(line, context.trim()))
        .take(MAX_SUGGESTIONS)
    {
        let (value, visible) = columns(line);
        if starts_lowercase(visible, &context) {
            add_candidate(value, &mut seen, &mut suggestions)?;
        }
    }
    let mut visited = Vec::new();
    for prefix in DELIMITERS {
        if suggestions.len() == MAX_SUGGESTIONS {
            break;
        }
        let Some(offsets) = offset_list(db, id, prefix, &context)? else {
            continue;
        };
        if visited.is_empty() {
            visited.resize(raw.len(), false);
        }
        for offset in std::str::from_utf8(&offsets)?.split('\t') {
            if suggestions.len() == MAX_SUGGESTIONS {
                return Ok(suggestions);
            }
            ensure!(
                !offset.is_empty() && offset.bytes().all(|byte| byte.is_ascii_digit()),
                "invalid QuickSearch suggestion offset"
            );
            let offset = offset.parse::<usize>()?;
            ensure!(
                offset < raw.len() && (offset == 0 || raw.as_bytes()[offset - 1] == b'\n'),
                "QuickSearch suggestion offset does not start a row"
            );
            let mut row_start = offset;
            while let Some(line) = next_unvisited_line(raw, &mut visited, &mut row_start) {
                if suggestions.len() == MAX_SUGGESTIONS {
                    return Ok(suggestions);
                }
                let (value, visible) = columns(line);
                let lower = visible.to_lowercase();
                let Some(pos) = lower.find(&context).filter(|pos| *pos > 0) else {
                    break;
                };
                if b" :{[(})]\\-".contains(&lower.as_bytes()[pos - 1]) {
                    let decoded = if line.contains('\t') {
                        std::borrow::Cow::Borrowed(value)
                    } else {
                        percent_encoding::percent_decode_str(value).decode_utf8()?
                    };
                    add_candidate(&decoded, &mut seen, &mut suggestions)?;
                }
            }
        }
    }
    Ok(suggestions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_offsets_consume_a_long_delimited_row_once() {
        let raw = format!("{}\nnext\n", "x".repeat(128 * 1024));
        let mut visited = vec![false; raw.len()];
        let mut start = 0;
        assert_eq!(
            next_unvisited_line(&raw, &mut visited, &mut start)
                .unwrap()
                .len(),
            128 * 1024
        );
        assert_eq!(start, 128 * 1024 + 1);
        for _ in 0..1000 {
            let mut repeated_start = 0;
            assert!(next_unvisited_line(&raw, &mut visited, &mut repeated_start).is_none());
            assert_eq!(repeated_start, 0);
        }
        assert_eq!(
            next_unvisited_line(&raw, &mut visited, &mut start),
            Some("next")
        );
    }

    #[tokio::test]
    async fn checks_release_and_preserves_leading_then_delimited_suggestions() {
        let path = std::env::temp_dir().join(format!(
            "flybase-quicksearch-suggestions-{}.sqlite",
            rand::random::<u64>()
        ));
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE dictionaries (id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL, raw BLOB NOT NULL, offset_count INTEGER NOT NULL);
             CREATE TABLE offsets (dictionary_id INTEGER NOT NULL, key BLOB NOT NULL, value BLOB NOT NULL, PRIMARY KEY (dictionary_id, key));
             INSERT INTO metadata VALUES ('schema','1'), ('release','FB2026_03'),
                ('scope','quicksearch-suggestions'), ('complete','true'),
                ('lookup_key_bytes','12'), ('dictionary_count','9'), ('offset_count','18');",
        ).unwrap();
        let raw =
            "smo\tsmo\nSmoMo\tSmoMo\nDvir\\smoky\tDvir\\smoky\nshape smo\tshape smo\nN\tNotch\n";
        let first = raw.find("Dvir").unwrap();
        let overlapping = raw.find("shape").unwrap().to_string();
        let offsets = format!("{first}\t{overlapping}");
        for (n, scope) in SuggestionScope::ALL.into_iter().enumerate() {
            let id = n as i64 + 1;
            let name = scope.dictionary();
            db.execute(
                "INSERT INTO dictionaries VALUES (?1, ?2, ?3, 2)",
                params![id, name, raw.as_bytes()],
            )
            .unwrap();
            db.execute(
                "INSERT INTO offsets VALUES (?1, ?2, ?3)",
                params![id, b"\\--smo".as_slice(), offsets.as_bytes()],
            )
            .unwrap();
            db.execute(
                "INSERT INTO offsets VALUES (?1, ?2, ?3)",
                params![id, b" --smo".as_slice(), overlapping.as_bytes()],
            )
            .unwrap();
        }
        drop(db);

        let index = QuickSearchSuggestions::load(&path, "FB2026_03").unwrap();
        let found = index
            .lookup(SuggestionScope::GeneSymbol, "SMO*".into())
            .await
            .unwrap();
        assert_eq!(found, ["smo", "SmoMo", "Dvir\\smoky", "shape smo"]);
        assert_eq!(
            index
                .lookup(SuggestionScope::GeneSymbol, "| 1 smo".into())
                .await
                .unwrap(),
            found
        );
        assert!(
            index
                .lookup(SuggestionScope::GeneSymbol, "not matching".into())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            index
                .lookup(SuggestionScope::GeneSymbol, "0".into())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            index
                .lookup(SuggestionScope::GeneSymbol, "| 1 ".into())
                .await
                .unwrap()
                .is_empty()
        );
        assert!(QuickSearchSuggestions::load(&path, "FB2026_02").is_err());
        drop(index);

        let db = Connection::open(&path).unwrap();
        db.execute(
            "UPDATE offsets SET value = zeroblob(?1) WHERE dictionary_id = 1",
            [MAX_OFFSET_BYTES + 1],
        )
        .unwrap();
        assert!(lookup(&db, &SuggestionScope::GeneSymbol.dictionary(), "smo").is_err());
        db.execute(
            "DELETE FROM offsets WHERE dictionary_id = (SELECT id FROM dictionaries WHERE name = ?1)",
            [SuggestionScope::GeneSymbol.dictionary()],
        )
        .unwrap();
        drop(db);
        assert!(QuickSearchSuggestions::load(&path, "FB2026_03").is_err());
        std::fs::remove_file(path).unwrap();
    }
}
