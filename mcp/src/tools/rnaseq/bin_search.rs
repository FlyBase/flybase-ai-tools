use super::{FlyBaseServer, MAX_CONDITIONS};
use crate::{
    backends::expression_bins::ExpressionBins,
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, report_link},
};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;

const TOOL: &str = "rnaseq_profile_search";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    AtLeast,
    AtMost,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BinCondition {
    /// A modENCODE dataset from list_options.
    dataset: String,
    /// One-based position in expression_bin_samples, inclusive.
    first_sample: usize,
    /// Last sample, inclusive. Omit for a single sample. Published named ranges appear in expression_bin_groups.
    last_sample: Option<usize>,
    comparison: Comparison,
    /// Published expression level, from 1 (zero RPKM) to 8 (over 1,000 RPKM).
    #[schemars(range(min = 1, max = 8))]
    bin: u8,
}

pub(super) fn invalid(tool: &'static str, arg: &'static str, message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool,
        arg,
        message: message.into(),
    }
}

pub(super) fn selected_indices(selected: Option<&[usize]>, width: usize) -> ToolResult<Vec<usize>> {
    let Some(selected) = selected else {
        return Ok((0..width).collect());
    };
    if selected.len() < 2
        || selected.len() > width
        || selected.iter().any(|i| !(1..=width).contains(i))
        || selected.iter().collect::<BTreeSet<_>>().len() != selected.len()
    {
        return Err(invalid(
            "rnaseq_similar_genes",
            "sample_indices",
            "choose at least two distinct one-based expression_bin_samples positions from this dataset",
        ));
    }
    Ok(selected.iter().map(|i| i - 1).collect())
}

fn matches(bins: &[u8], comparison: Comparison, level: u8) -> bool {
    match comparison {
        Comparison::AtLeast => bins.iter().any(|&v| v >= level),
        Comparison::AtMost => bins.iter().all(|&v| v <= level),
    }
}

fn matching_genes(index: &ExpressionBins, conditions: &[BinCondition]) -> ToolResult<Vec<String>> {
    let mut selections = Vec::new();
    for c in conditions {
        let ds = index.dataset(&c.dataset).ok_or_else(|| {
            invalid(
                TOOL,
                "dataset",
                "choose a modENCODE dataset with expression_bin_samples from list_options",
            )
        })?;
        let last = c.last_sample.unwrap_or(c.first_sample);
        if c.first_sample == 0
            || c.first_sample > last
            || last > ds.samples.len()
            || !(1..=8).contains(&c.bin)
        {
            return Err(invalid(
                TOOL,
                "bin_conditions",
                "use an ordered inclusive sample range within this dataset and a bin from 1 to 8",
            ));
        }
        selections.push((ds, c.first_sample - 1..last, c.comparison, c.bin));
    }
    let base = selections
        .iter()
        .map(|(ds, ..)| ds)
        .min_by_key(|ds| ds.count())
        .ok_or_else(|| {
            invalid(
                TOOL,
                "bin_conditions",
                "supply at least one binned condition",
            )
        })?;
    Ok(base
        .profiles
        .keys()
        .filter(|id| {
            selections.iter().all(|(ds, range, comparison, level)| {
                ds.profiles
                    .get(*id)
                    .is_some_and(|profile| matches(&profile[range.clone()], *comparison, *level))
            })
        })
        .cloned()
        .collect())
}

impl FlyBaseServer {
    pub(super) async fn bin_profile_search(
        &self,
        conditions: &[BinCondition],
        offset: Option<u32>,
        limit: Option<u32>,
    ) -> ToolResult<CallToolResult> {
        if !(1..=MAX_CONDITIONS).contains(&conditions.len()) {
            return Err(invalid(
                TOOL,
                "bin_conditions",
                "supply one to ten binned conditions",
            ));
        }
        let index = self
            .expression_bins
            .clone()
            .ok_or_else(|| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "release expression bins are unavailable".into(),
            })?;
        let offset = offset.unwrap_or(0) as usize;
        let limit = clamp_limit(limit) as usize;
        let permit = self.limits.heavy(TOOL).await?;
        let copy = conditions.to_vec();
        let ids = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            matching_genes(&index, &copy)
        })
        .await
        .map_err(|_| ToolError::BackendUnavailable {
            tool: TOOL,
            message: "expression profile search interrupted".into(),
        })??;
        let genes: Vec<_> = ids
            .iter()
            .skip(offset)
            .take(limit)
            .map(|id| json!({"id":id,"link":report_link(id)}))
            .collect();
        let next = offset + genes.len();
        Ok(Envelope::new(TOOL, &self.release)
            .summary(format!(
                "{} genes meet all {} binned conditions.",
                ids.len(),
                conditions.len()
            ))
            .field("bin_conditions", json!(conditions))
            .field("genes", json!(genes))
            .field("total", json!(ids.len()))
            .field("offset", json!(offset))
            .field("has_more", json!(next < ids.len()))
            .field("next_offset", json!((next < ids.len()).then_some(next)))
            .finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thresholds_and_selection() {
        assert!(matches(&[2, 5, 1], Comparison::AtLeast, 5));
        assert!(!matches(&[2, 5, 1], Comparison::AtMost, 4));
        assert!(matches(&[2, 5, 1], Comparison::AtMost, 5));
        assert_eq!(selected_indices(Some(&[3, 1]), 3).unwrap(), vec![2, 0]);
        for bad in [&[0, 1][..], &[1, 4], &[2, 2], &[1]] {
            assert!(selected_indices(Some(bad), 3).is_err());
        }
    }
}
