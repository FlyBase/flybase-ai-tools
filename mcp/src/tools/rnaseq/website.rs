use super::{ProfileSearchParams, SimilarGenesParams};
use crate::{
    backends::rnaseq_profiles::{DatasetId, RnaSeqProfiles},
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, report_link},
    server::FlyBaseServer,
};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc};

const PROFILE: &str = "rnaseq_profile_search";
const SIMILAR: &str = "rnaseq_similar_genes";
const MAX_LEGS: usize = 4;
const MAX_CONDITIONS: usize = 64;

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RnaSeqMode {
    /// Conventional RPKM values (default).
    Rpkm,
    /// Website QuickSearch expression bins.
    Website,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WebsiteLeg {
    /// Website dataset from list_options.
    dataset: DatasetId,
    /// One or more conditions in this dataset. Every condition must match.
    #[schemars(length(min = 1, max = 64))]
    conditions: Vec<WebsiteCondition>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WebsiteCondition {
    /// One-based sample number. Use last_sample for an inclusive range.
    #[schemars(range(min = 1))]
    first_sample: usize,
    /// Optional end of an inclusive sample range. Reversed ranges are normalized.
    #[schemars(range(min = 1))]
    last_sample: Option<usize>,
    comparison: Comparison,
    /// Website expression level bin, from 1 to 8.
    #[schemars(range(min = 1, max = 8))]
    bin: u8,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Comparison {
    /// Any sample in the range must have a bin at or above the threshold.
    AtLeast,
    /// Every sample in the range must have a bin at or below the threshold.
    AtMost,
}

impl WebsiteCondition {
    fn valid(&self, width: usize) -> bool {
        (1..=width).contains(&self.first_sample)
            && self
                .last_sample
                .is_none_or(|last| (1..=width).contains(&last))
            && (1..=8).contains(&self.bin)
    }

    fn matches(&self, bins: &[u8]) -> bool {
        let last = self.last_sample.unwrap_or(self.first_sample);
        let start = self.first_sample.min(last) - 1;
        let end = self.first_sample.max(last);
        let samples = &bins[start..end];
        match self.comparison {
            Comparison::AtLeast => samples.iter().any(|&value| value >= self.bin),
            Comparison::AtMost => samples.iter().all(|&value| value <= self.bin),
        }
    }
}

impl FlyBaseServer {
    fn website_profiles(&self, tool: &'static str) -> ToolResult<Arc<RnaSeqProfiles>> {
        self.rnaseq_profiles
            .clone()
            .ok_or_else(|| ToolError::BackendUnavailable {
                tool,
                message: "release-local website RNA-seq profiles are not configured".into(),
            })
    }

    pub(super) async fn website_profile_search(
        &self,
        p: ProfileSearchParams,
    ) -> ToolResult<CallToolResult> {
        if p.conditions.is_some() {
            return Err(invalid(
                PROFILE,
                "conditions",
                "use legs for website bin thresholds",
            ));
        }
        if p.species.as_ref().is_some_and(|s| {
            !matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "dmel" | "d. melanogaster" | "drosophila melanogaster"
            )
        }) {
            return Err(invalid(
                PROFILE,
                "species",
                "website profiles are available for D. melanogaster",
            ));
        }
        let data = self.website_profiles(PROFILE)?;
        if p.list_options.unwrap_or(false) {
            if p.legs.is_some() || p.offset.is_some() || p.limit.is_some() {
                return Err(invalid(
                    PROFILE,
                    "list_options",
                    "list options without legs or paging",
                ));
            }
            return Ok(options(PROFILE, &self.release, &data));
        }
        let legs = p.legs.ok_or_else(|| {
            invalid(
                PROFILE,
                "legs",
                "provide one to four datasets with bin conditions",
            )
        })?;
        if !(1..=MAX_LEGS).contains(&legs.len()) {
            return Err(invalid(
                PROFILE,
                "legs",
                "provide one to four datasets with bin conditions",
            ));
        }
        let window = PageWindow::new(p.offset, p.limit);
        let permit = self.limits.heavy(PROFILE).await?;
        let release = self.release.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let (matches, empty_leg) = matching_ids(&data, &legs)?;
            let total = matches.len();
            let ids: Vec<_> = matches
                .into_iter()
                .skip(window.offset)
                .take(window.limit)
                .collect();
            Ok(window.finish(
                Envelope::new(PROFILE, &release)
                    .summary(format!(
                        "{total} genes match the website RNA-seq bin profile."
                    ))
                    .field("mode", json!("website"))
                    .field("legs", json!(legs))
                    .field("stopped_at_empty_leg", json!(empty_leg))
                    .field("ids", json!(ids)),
                total,
                ids.len(),
            ))
        })
        .await
        .map_err(|error| worker_error(PROFILE, error))?
    }

    pub(super) async fn website_similar_genes(
        &self,
        p: SimilarGenesParams,
    ) -> ToolResult<CallToolResult> {
        if p.min_correlation.is_some() {
            return Err(invalid(
                SIMILAR,
                "min_correlation",
                "website rankings use nmax and paging",
            ));
        }
        let data = self.website_profiles(SIMILAR)?;
        if p.list_options.unwrap_or(false) {
            if p.dataset.is_some()
                || p.id.is_some()
                || p.sample_indices.is_some()
                || p.nmax.is_some()
                || p.offset.is_some()
                || p.limit.is_some()
            {
                return Err(invalid(
                    SIMILAR,
                    "list_options",
                    "list options without a query or paging",
                ));
            }
            return Ok(options(SIMILAR, &self.release, &data));
        }
        let dataset = p
            .dataset
            .as_deref()
            .and_then(DatasetId::parse)
            .ok_or_else(|| {
                invalid(
                    SIMILAR,
                    "dataset",
                    "choose a website dataset from list_options",
                )
            })?;
        let width = data.dataset(dataset).labels().len();
        let points = p.sample_indices.unwrap_or_else(|| (0..width).collect());
        if points.is_empty() || points.len() > width || points.iter().any(|&index| index >= width) {
            return Err(invalid(
                SIMILAR,
                "sample_indices",
                format!("provide one to {width} zero-based sample indices below {width}"),
            ));
        }
        let raw = p.id.as_deref().unwrap_or("").trim();
        if raw.is_empty() || raw.len() > 512 || raw.chars().any(char::is_control) {
            return Err(invalid(
                SIMILAR,
                "id",
                "supply an FBgn ID or exact website gene symbol",
            ));
        }
        let gene = data
            .resolve(raw)
            .filter(|id| data.dataset(dataset).find(id).is_some())
            .ok_or_else(|| ToolError::NotFound {
                tool: SIMILAR,
                message: format!("no profile for {raw} in {}", dataset.name()),
            })?
            .to_owned();
        let window = PageWindow::new(p.offset, p.limit);
        let nmax = p.nmax.unwrap_or(100);
        let permit = self.limits.heavy(SIMILAR).await?;
        let release = self.release.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            similarity_page(&data, &release, dataset, &gene, &points, nmax, window)
        })
        .await
        .map_err(|error| worker_error(SIMILAR, error))
    }
}

fn matching_ids<'a>(
    data: &'a RnaSeqProfiles,
    legs: &[WebsiteLeg],
) -> ToolResult<(BTreeSet<&'a str>, Option<usize>)> {
    for leg in legs {
        let width = data.dataset(leg.dataset).labels().len();
        if !(1..=MAX_CONDITIONS).contains(&leg.conditions.len())
            || !leg
                .conditions
                .iter()
                .all(|condition| condition.valid(width))
        {
            return Err(invalid(
                PROFILE,
                "legs",
                format!(
                    "{} supports one to {MAX_CONDITIONS} conditions with samples 1–{width} and bins 1–8",
                    leg.dataset.name()
                ),
            ));
        }
    }

    let mut result: Option<BTreeSet<&str>> = None;
    for (index, leg) in legs.iter().enumerate() {
        let matches: BTreeSet<_> = data
            .dataset(leg.dataset)
            .profiles
            .iter()
            .filter(|profile| {
                leg.conditions
                    .iter()
                    .all(|condition| condition.matches(&profile.bins))
            })
            .map(|profile| profile.id.as_str())
            .collect();
        // An empty native leg leaves the previous intersection and ends processing.
        if matches.is_empty() {
            return Ok((result.unwrap_or_default(), Some(index + 1)));
        }
        if let Some(previous) = &mut result {
            previous.retain(|id| matches.contains(id));
        } else {
            result = Some(matches);
        }
    }
    Ok((result.unwrap_or_default(), None))
}

fn correlation(query: &[u8], probe: &[u8], points: &[usize]) -> f64 {
    let query_mean = query.iter().map(|&value| f64::from(value)).sum::<f64>() / query.len() as f64;
    let probe_mean = points
        .iter()
        .map(|&point| f64::from(probe[point]))
        .sum::<f64>()
        / points.len() as f64;
    let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
    for (&x, &point) in query.iter().zip(points) {
        let dx = f64::from(x) - query_mean;
        let dy = f64::from(probe[point]) - probe_mean;
        xx += dx * dx;
        yy += dy * dy;
        xy += dx * dy;
    }
    let denominator = (xx * yy).sqrt();
    xy * 100.0
        / if denominator == 0.0 {
            0.001
        } else {
            denominator
        }
}

fn similarity_page(
    data: &RnaSeqProfiles,
    release: &str,
    dataset: DatasetId,
    gene: &str,
    points: &[usize],
    nmax: u64,
    window: PageWindow,
) -> CallToolResult {
    let ds = data.dataset(dataset);
    let project = |bins: &[u8]| points.iter().map(|&point| bins[point]).collect::<Vec<_>>();
    let seed = ds
        .find(gene)
        .expect("verified gene belongs to this immutable dataset");
    let query_profile = project(&seed.bins);
    let mut ranked: Vec<_> = ds
        .profiles
        .iter()
        .map(|profile| (profile, correlation(&query_profile, &profile.bins, points)))
        .collect();
    ranked.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
    let total = nmax.saturating_add(1).min(ranked.len() as u64) as usize;
    let similar: Vec<_> = ranked.into_iter().take(total).skip(window.offset).take(window.limit).map(|(profile, score)| {
        json!({"id": profile.id, "symbol": data.symbol(&profile.id), "profile": project(&profile.bins),
               "correlation_percent": score, "link": report_link(&profile.id)})
    }).collect();
    window.finish(Envelope::new(SIMILAR, release)
        .summary(format!("{total} genes in the website RNA-seq similarity ranking for {gene}."))
        .field("mode", json!("website"))
        .field("query", json!({"id":gene,"symbol":data.symbol(gene),"dataset":dataset,"sample_indices":points,
            "profile":query_profile,"genes_compared":ds.profiles.len()}))
        .field("nmax", json!(nmax))
        .field("similar", json!(similar))
        .link("report", report_link(gene)), total, similar.len())
}

fn options(tool: &'static str, release: &str, data: &RnaSeqProfiles) -> CallToolResult {
    let datasets: Vec<Value> = DatasetId::ALL
        .into_iter()
        .map(|id| {
            let dataset = data.dataset(id);
            let samples: Vec<_> = dataset.labels().iter().enumerate().map(|(index, label)| {
            json!({"profile_sample": index + 1, "similarity_index": index, "label": label})
        }).collect();
            json!({"dataset":id,"samples":samples,"profile_groups":dataset.groups(),
            "gene_count":dataset.profiles.len(),"value_type":"expression_bin"})
        })
        .collect();
    Envelope::new(tool, release)
        .summary("Four website modENCODE RNA-seq bin datasets.")
        .field("mode", json!("website"))
        .field("species", json!("Dmel"))
        .field("bins", json!([1, 2, 3, 4, 5, 6, 7, 8]))
        .field("datasets", json!(datasets))
        .finish()
}

struct PageWindow {
    offset: usize,
    limit: usize,
}

impl PageWindow {
    fn new(offset: Option<u32>, limit: Option<u32>) -> Self {
        Self {
            offset: offset.unwrap_or(0) as usize,
            limit: clamp_limit(limit) as usize,
        }
    }

    fn finish(self, envelope: Envelope, total: usize, returned: usize) -> CallToolResult {
        let next = self.offset.saturating_add(returned);
        let has_more = next < total;
        envelope
            .field("total", json!(total))
            .field("returned", json!(returned))
            .field("offset", json!(self.offset))
            .field("limit", json!(self.limit))
            .field("has_more", json!(has_more))
            .field("next_offset", json!(has_more.then_some(next)))
            .finish()
    }
}

fn invalid(tool: &'static str, arg: &'static str, message: impl Into<String>) -> ToolError {
    ToolError::InvalidInput {
        tool,
        arg,
        message: message.into(),
    }
}

fn worker_error(tool: &'static str, error: tokio::task::JoinError) -> ToolError {
    tracing::error!(tool, %error, "website RNA-seq calculation failed");
    ToolError::BackendUnavailable {
        tool,
        message: "website RNA-seq calculation failed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_uses_any_high_all_low_and_normalizes_direction() {
        let high = WebsiteCondition {
            first_sample: 3,
            last_sample: Some(1),
            comparison: Comparison::AtLeast,
            bin: 8,
        };
        let low = WebsiteCondition {
            comparison: Comparison::AtMost,
            bin: 2,
            ..high
        };
        assert!(high.valid(3) && high.matches(&[1, 8, 2]));
        assert!(!low.matches(&[1, 8, 2]));
        assert!(low.matches(&[1, 2, 2]));
        assert!(!high.valid(2));
    }

    #[test]
    fn validates_all_legs_before_matching_and_preserves_the_last_nonempty_result() {
        let data = RnaSeqProfiles::single_dataset_fixture(
            DatasetId::Stages,
            &[("gene_a", &[7, 2]), ("gene_b", &[5, 1])],
        );
        let leg = |sample, bin| WebsiteLeg {
            dataset: DatasetId::Stages,
            conditions: vec![WebsiteCondition {
                first_sample: sample,
                last_sample: None,
                comparison: Comparison::AtLeast,
                bin,
            }],
        };
        for first_bin in [1, 8] {
            for invalid_sample in [0, 99] {
                assert!(matches!(
                    matching_ids(&data, &[leg(1, first_bin), leg(invalid_sample, 1)]),
                    Err(ToolError::InvalidInput { arg: "legs", .. })
                ));
            }
        }
        assert_eq!(
            matching_ids(&data, &[leg(1, 5), leg(2, 2)]).unwrap(),
            (BTreeSet::from(["gene_a"]), None)
        );
        assert_eq!(
            matching_ids(&data, &[leg(1, 5), leg(2, 8)]).unwrap(),
            (BTreeSet::from(["gene_a", "gene_b"]), Some(2))
        );
    }

    #[test]
    fn correlation_matches_signed_percent_and_constant_profile_rules() {
        let points = [2, 0, 0, 1];
        assert_eq!(correlation(&[3, 1, 1, 2], &[1, 2, 3], &points), 100.0);
        assert_eq!(correlation(&[3, 1, 1, 2], &[3, 2, 1], &points), -100.0);
        assert_eq!(correlation(&[3, 1, 1, 2], &[1, 1, 1], &points), 0.0);
        assert_eq!(correlation(&[1], &[2], &[0]), 0.0);
    }
}
