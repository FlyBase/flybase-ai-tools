//! Evaluate ordinary QueryBuilder segments in their requested output class.
use super::{
    Clause, Envelope, QueryRecords, RecordClass, TOOL, ToolError, ToolResult, clamp_limit, invalid,
    paged,
};
use crate::{
    backends::{
        query_records::{Join, Predicate, SpeciesScope},
        record_xrefs::{MAX_SCAN_BYTES, RecordXrefs},
    },
    server::FlyBaseServer,
};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;

const MAX_SEGMENTS: usize = 4;
const MAX_SOURCE_MATCHES: i64 = 512;
const MAX_TARGET_IDS: usize = 10_000;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectedQuery {
    /// Output class. Choose gene, allele, or reference.
    target_class: RecordClass,
    /// One to four ordinary gene or allele segments. At least one must change class.
    #[schemars(length(min = 1, max = 4))]
    segments: Vec<Segment>,
    /// The release scope for the query. Choose Dmel (default) or all.
    species: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Segment {
    /// The class whose field and predicate are searched in this segment.
    data_class: RecordClass,
    /// Field selector from list_options for the segment's class.
    field: String,
    predicate: Predicate,
    /// Required after the first segment. Combine projected output IDs from left to right.
    join: Option<Join>,
}

pub(super) fn options() -> serde_json::Value {
    json!({
        "source_classes":["gene","allele"], "target_classes":["gene","allele","reference"],
        "species":["Dmel","all"], "max_segments":MAX_SEGMENTS,
        "max_source_matches":MAX_SOURCE_MATCHES, "max_target_ids":MAX_TARGET_IDS
    })
}

fn validate_target(class: RecordClass) -> ToolResult<&'static str> {
    match class {
        RecordClass::Gene => Ok("FBgn"),
        RecordClass::Allele => Ok("FBal"),
        RecordClass::Reference => Ok("FBrf"),
        _ => Err(invalid(
            "projected_query.target_class",
            "choose gene, allele, or reference",
        )),
    }
}

fn limited(message: &str) -> ToolError {
    ToolError::LimitExceeded {
        tool: TOOL,
        message: message.into(),
    }
}

fn unavailable() -> ToolError {
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "the release relationship catalog could not be read".into(),
    }
}

fn project(
    segments: Vec<(bool, Option<Join>, Vec<String>)>,
    xrefs: &RecordXrefs,
    target: &str,
) -> ToolResult<BTreeSet<String>> {
    let mut scan_budget = MAX_SCAN_BYTES;
    let mut accumulated = BTreeSet::new();
    for (changes_class, join, ids) in segments {
        let projected = if changes_class {
            let mut projected = BTreeSet::new();
            for id in ids {
                let associated = xrefs
                    .conversion_targets(&id, target, &mut scan_budget)
                    .map_err(|error| {
                        tracing::error!(tool = TOOL, %error, "QueryBuilder projection catalog read failed");
                        unavailable()
                    })?
                    .ok_or_else(|| limited("projected query exceeded its catalog scan limit; narrow the input segments"))?;
                projected.extend(associated);
                if projected.len() > MAX_TARGET_IDS {
                    return Err(limited(
                        "projected query returned too many target IDs; narrow the input segments",
                    ));
                }
            }
            projected
        } else {
            ids.into_iter().collect()
        };
        combine(&mut accumulated, join, projected);
        if accumulated.len() > MAX_TARGET_IDS {
            return Err(limited(
                "projected query returned too many target IDs; narrow the input segments",
            ));
        }
    }
    Ok(accumulated)
}

fn combine(accumulated: &mut BTreeSet<String>, join: Option<Join>, projected: BTreeSet<String>) {
    match join {
        None => *accumulated = projected,
        Some(Join::And) => accumulated.retain(|id| projected.contains(id)),
        Some(Join::Or) => accumulated.extend(projected),
        Some(Join::ButNot) => accumulated.retain(|id| !projected.contains(id)),
    }
}

impl ProjectedQuery {
    pub(super) async fn respond(
        self,
        server: &FlyBaseServer,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> ToolResult<CallToolResult> {
        let target = validate_target(self.target_class)?;
        let species = match self.species.as_deref().unwrap_or("Dmel").trim() {
            value if value.eq_ignore_ascii_case("Dmel") => Some("Dmel"),
            value if value.eq_ignore_ascii_case("all") => None,
            _ => return Err(invalid("projected_query.species", "choose Dmel or all")),
        };
        if !(1..=MAX_SEGMENTS).contains(&self.segments.len())
            || self
                .segments
                .iter()
                .all(|segment| segment.data_class == self.target_class)
        {
            return Err(invalid(
                "projected_query.segments",
                "use one to four segments with at least one cross-class projection",
            ));
        }
        for (number, leg) in self.segments.iter().enumerate() {
            if !matches!(leg.data_class, RecordClass::Gene | RecordClass::Allele)
                || matches!(
                    leg.field.as_str(),
                    "go_term" | "expression_context" | "gbrowse_exon_count"
                )
            {
                return Err(invalid(
                    "projected_query.segments",
                    "use ordinary named gene or allele fields",
                ));
            }
            if leg.join.is_some() != (number > 0) {
                return Err(invalid(
                    "projected_query.segments",
                    "omit the first join and specify one on every later segment",
                ));
            }
        }
        let index =
            server
                .query_records
                .as_deref()
                .ok_or_else(|| ToolError::BackendUnavailable {
                    tool: TOOL,
                    message: "the release query index is unavailable".into(),
                })?;
        let queries = self
            .segments
            .into_iter()
            .map(|leg| {
                let clause = Clause {
                    field: leg.field,
                    predicate: leg.predicate,
                    join: None,
                };
                let query = index.compile(leg.data_class, species, Some(&[clause]), None)?;
                Ok((leg.data_class != self.target_class, leg.join, query))
            })
            .collect::<ToolResult<Vec<_>>>()?;
        let xrefs = server
            .record_xrefs
            .as_ref()
            .ok_or_else(|| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "the release relationship catalog is unavailable".into(),
            })?
            .clone();
        let permit = server.limits.heavy(TOOL).await?;

        let mut segments = Vec::with_capacity(queries.len());
        let mut remaining = MAX_SOURCE_MATCHES;
        for (changes_class, join, query) in queries {
            let (total, ids) = index.records_page(query, remaining.max(1), 0).await?;
            if total > remaining {
                return Err(limited(
                    "projected query matched more than 512 input records across its segments; narrow the predicates",
                ));
            }
            remaining -= total;
            segments.push((changes_class, join, ids));
        }
        let (ids, _permit) = tokio::task::spawn_blocking(move || {
            project(segments, &xrefs, target).map(|ids| (ids, permit))
        })
        .await
        .map_err(|_| unavailable())??;
        let ids = filtered_ids(index, self.target_class, species, ids).await?;
        let total = ids.len();
        let limit = clamp_limit(limit);
        let offset = i64::from(offset.unwrap_or_default());
        let page: Vec<_> = ids
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .collect();
        let returned = page.len();
        Ok(paged(
            Envelope::new(TOOL, &server.release)
                .summary(format!(
                    "{total} matching {} records after projection.",
                    self.target_class.key()
                ))
                .field("data_class", json!(self.target_class))
                .field("species", json!(species.unwrap_or("all")))
                .field("ids", json!(page))
                .field("limit", json!(limit))
                .field("offset", json!(offset)),
            total as i64,
            offset,
            returned,
        ))
    }
}

async fn filtered_ids(
    index: &QueryRecords,
    target: RecordClass,
    species: Option<&str>,
    ids: BTreeSet<String>,
) -> ToolResult<Vec<String>> {
    let ids: Vec<_> = ids.into_iter().collect();
    let Some(species) = species else {
        return Ok(ids);
    };
    if ids.is_empty()
        || matches!(
            index.species_scope(target, species, false),
            SpeciesScope::ReferenceExempt
        )
    {
        return Ok(ids);
    }
    let query = index.compile(target, Some(species), None, Some(&ids))?;
    Ok(index.records_page(query, ids.len() as i64, 0).await?.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_boolean_joins_to_projected_target_ids() {
        let ids = |values: &[&str]| values.iter().map(|x| x.to_string()).collect();
        let mut actual = BTreeSet::new();
        combine(&mut actual, None, ids(&["FBal1", "FBal2"]));
        combine(&mut actual, Some(Join::Or), ids(&["FBal3", "FBal2"]));
        combine(&mut actual, Some(Join::ButNot), ids(&["FBal1"]));
        combine(&mut actual, Some(Join::And), ids(&["FBal2", "FBal1"]));
        assert_eq!(actual, ids(&["FBal2"]));
    }
}
