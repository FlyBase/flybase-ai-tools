use crate::{
    backends::rnaseq_region::{SignalDataset, SignalWindow, TOOL},
    error::ToolError,
    output::{Envelope, complete, report_link},
    server::FlyBaseServer,
};
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::BTreeMap, time::Instant};

const MAX_SPAN: i64 = 100_000;
const MAX_RUN_SPAN: i64 = 2_048;
const MAX_REGIONS: usize = 20;

#[derive(Clone, Copy, Default, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    #[default]
    Mean,
    Runs,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SignalParams {
    /// Dmel reference name. modENCODE supports 2L, 2R, 3L, 3R, X and 4. Start-site datasets also accept exact release FASTA names.
    chromosome: Option<String>,
    /// First base of the region, 1-based and inclusive.
    start: Option<i64>,
    /// Last base, inclusive. The maximum span is 100,000 bases for means and 2,048 bases for runs.
    end: Option<i64>,
    /// Ordered windows for means. Supply 1–20 windows totaling at most 100,000 bases.
    /// Repeated and overlapping windows return separate rows. Omit the top-level interval fields.
    regions: Option<Vec<SignalWindow>>,
    /// Regional RNA-seq or capped transcript 5′-end dataset. Defaults to developmental stages (celniker_wiggle).
    dataset: Option<SignalDataset>,
    /// Mean across the interval for every sample, or exact inclusive signal runs for one sample.
    mode: Option<Mode>,
    /// Exact case-sensitive sample key for runs, including the strand suffix where present.
    sample: Option<String>,
    /// Exact native track key from list_options. Use with list_options to get its samples, source and download information.
    native_track: Option<String>,
    /// List installed datasets and native track keys. Select dataset or native_track to narrow the response.
    #[serde(default)]
    list_options: bool,
}

impl SignalParams {
    fn interval(
        &self,
        references: Option<&BTreeMap<String, i64>>,
    ) -> Result<(String, i64, i64), ToolError> {
        let (Some(chromosome), Some(start), Some(end)) = (&self.chromosome, self.start, self.end)
        else {
            return Err(ToolError::InvalidInput {
                tool: TOOL,
                arg: "chromosome/start/end",
                message: "provide a complete interval, or set list_options=true".into(),
            });
        };
        let max_span = if self.mode == Some(Mode::Runs) {
            MAX_RUN_SPAN
        } else {
            MAX_SPAN
        };
        let region = validate_window(chromosome, start, end, max_span, references)?;
        Ok((region.chromosome, region.start, region.end))
    }

    fn ordered_windows(
        &self,
        windows: &[SignalWindow],
        references: Option<&BTreeMap<String, i64>>,
    ) -> Result<Vec<SignalWindow>, ToolError> {
        if self.chromosome.is_some()
            || self.start.is_some()
            || self.end.is_some()
            || self.sample.is_some()
            || self.mode == Some(Mode::Runs)
        {
            return Err(ToolError::InvalidInput {
                tool: TOOL,
                arg: "regions",
                message: "use regions for means without a sample or top-level interval".into(),
            });
        }
        if windows.is_empty() {
            return Err(ToolError::InvalidInput {
                tool: TOOL,
                arg: "regions",
                message: "provide at least one window".into(),
            });
        }
        if windows.len() > MAX_REGIONS {
            return Err(ToolError::LimitExceeded {
                tool: TOOL,
                message: format!("use at most {MAX_REGIONS} windows"),
            });
        }
        let regions = windows
            .iter()
            .map(|window| {
                validate_window(
                    &window.chromosome,
                    window.start,
                    window.end,
                    MAX_SPAN,
                    references,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let span = regions
            .iter()
            .map(|window| window.end - window.start + 1)
            .sum::<i64>();
        if span > MAX_SPAN {
            return Err(ToolError::LimitExceeded {
                tool: TOOL,
                message: format!("combined region span exceeds {MAX_SPAN} bases"),
            });
        }
        Ok(regions)
    }
}

fn validate_window(
    chromosome: &str,
    start: i64,
    end: i64,
    max_span: i64,
    references: Option<&BTreeMap<String, i64>>,
) -> Result<SignalWindow, ToolError> {
    let raw = chromosome.trim();
    let chromosome = if references.is_some_and(|r| r.contains_key(raw)) {
        raw.to_string()
    } else {
        raw.to_ascii_uppercase()
    };
    let length = if let Some(references) = references {
        *references
            .get(&chromosome)
            .ok_or_else(|| ToolError::InvalidInput {
                tool: TOOL,
                arg: "chromosome",
                message: "use a Dmel Release 6 FASTA reference name".into(),
            })?
    } else {
        // Release 6 reference chromosome-arm lengths (dos Santos et al., 2015, Table 2).
        match chromosome.as_str() {
            "2L" => 23_513_712,
            "2R" => 25_286_936,
            "3L" => 28_110_227,
            "3R" => 32_079_331,
            "X" => 23_542_271,
            "4" => 1_348_131,
            _ => {
                return Err(ToolError::InvalidInput {
                    tool: TOOL,
                    arg: "chromosome",
                    message: "use a Dmel chromosome arm: 2L, 2R, 3L, 3R, X or 4".into(),
                });
            }
        }
    };
    if start < 1 || end < start || end > length {
        return Err(ToolError::InvalidInput {
            tool: TOOL,
            arg: "start/end",
            message: format!(
                "use 1-based inclusive coordinates between 1 and {length}, with start <= end"
            ),
        });
    }
    if end - start + 1 > max_span {
        return Err(ToolError::LimitExceeded {
            tool: TOOL,
            message: format!("region exceeds {max_span} bases; narrow the interval"),
        });
    }
    Ok(SignalWindow {
        chromosome,
        start,
        end,
    })
}

#[tool_router(router = tool_router_rnaseq_region, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "rnaseq_by_region",
        description = "Read modENCODE RNA-seq coverage or RAMPAGE and MachiBase capped 5′-end signal on Dmel Release 6 using 1-based inclusive coordinates. Mean mode returns per-sample averages over up to 100,000 bases. Supply regions for per-window means over up to 20 ordered windows totaling 100,000 bases, including repeated or overlapping windows. For a transcript, get exon coordinates with get_report first. Runs mode returns exact signal intervals over up to 2,048 bases for one named sample. Use list_options=true for datasets, units, sample/strand keys and native signal track downloads. Start-site values use the FlyBase signal scale and corrected genomic coordinates. Numeric zero is distinct from a missing sample/chromosome index."
    )]
    pub(crate) async fn rnaseq_by_region(
        &self,
        Parameters(params): Parameters<SignalParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let result = async {
            let source =
                self.rnaseq_region
                    .as_ref()
                    .ok_or_else(|| ToolError::BackendUnavailable {
                        tool: TOOL,
                        message: "RNA-seq signal data are unavailable for this release or server"
                            .into(),
                    })?;
            if params.list_options {
                if params.mode.is_some()
                    || params.sample.is_some()
                    || params.chromosome.is_some()
                    || params.start.is_some()
                    || params.end.is_some()
                    || params.regions.is_some()
                {
                    return Err(ToolError::InvalidInput {
                        tool: TOOL,
                        arg: "list_options",
                        message: "only dataset or native_track can be used with list_options=true"
                            .into(),
                    });
                }
                if let Some(track) = &params.native_track {
                    if params.dataset.is_some() {
                        return Err(ToolError::InvalidInput {
                            tool: TOOL,
                            arg: "native_track",
                            message: "select either a dataset or a native track".into(),
                        });
                    }
                    if source.native_tracks.is_empty() {
                        return Err(ToolError::BackendUnavailable {
                            tool: TOOL,
                            message: "native signal track metadata is unavailable for this release"
                                .into(),
                        });
                    }
                    let details =
                        source
                            .native_tracks
                            .get(track)
                            .ok_or_else(|| ToolError::InvalidInput {
                                tool: TOOL,
                                arg: "native_track",
                                message: "choose an exact native_track from list_options".into(),
                            })?;
                    return Ok(Envelope::new(TOOL, &self.release)
                        .summary(format!("Samples and sources for {track}."))
                        .field("native_track", details.clone())
                        .finish());
                }
                let datasets = source.options(params.dataset)?;
                let mut envelope = Envelope::new(TOOL, &self.release);
                if params.dataset.is_none() && !source.native_tracks.is_empty() {
                    envelope = envelope.field(
                        "native_tracks",
                        json!(source.native_tracks.keys().collect::<Vec<_>>()),
                    );
                }
                let units = params.dataset.map(SignalDataset::units).unwrap_or_else(|| {
                    if datasets
                        .iter()
                        .all(|dataset| dataset["units"] == SignalDataset::CelnikerWiggle.units())
                    {
                        SignalDataset::CelnikerWiggle.units()
                    } else {
                        "see units for each dataset"
                    }
                });
                return Ok(envelope
                    .summary(format!(
                        "{} installed regional signal dataset(s).",
                        datasets.len()
                    ))
                    .field("datasets", json!(datasets))
                    .field("assembly", json!("Dmel Release 6"))
                    .field("coordinate_system", json!("1-based inclusive"))
                    .field("units", json!(units))
                    .field("maximum_span", json!({"mean":MAX_SPAN,"runs":MAX_RUN_SPAN}))
                    .field("maximum_regions", json!(MAX_REGIONS))
                    .finish());
            }
            if params.native_track.is_some() {
                return Err(ToolError::InvalidInput {
                    tool: TOOL,
                    arg: "native_track",
                    message: "use native_track with list_options=true".into(),
                });
            }
            let dataset = params.dataset.unwrap_or_default();
            let envelope = |report: &str, mode: Mode| {
                Envelope::new(TOOL, &self.release)
                    .link("dataset_report", report_link(report))
                    .field("dataset", json!(dataset))
                    .field("species", json!("Dmel"))
                    .field("assembly", json!("Dmel Release 6"))
                    .field("units", json!(dataset.units()))
                    .field("coordinate_system", json!("1-based inclusive"))
                    .field("mode", json!(mode))
            };
            if let Some(windows) = params.regions.as_deref() {
                let regions = params.ordered_windows(windows, source.references(dataset)?)?;
                let result = source.window_means(dataset, regions).await?;
                return Ok(envelope(&result.report, Mode::Mean)
                    .summary(format!(
                        "RNA-seq signal means across {} supplied windows.",
                        result.windows.len()
                    ))
                    .field("subsets", json!(result.subsets))
                    .field("regions", json!(result.windows))
                    .finish());
            }
            let (chromosome, start, end) = params.interval(source.references(dataset)?)?;
            let mode = params.mode.unwrap_or_default();
            if (mode == Mode::Runs) != params.sample.is_some() {
                return Err(ToolError::InvalidInput {
                    tool: TOOL,
                    arg: "sample",
                    message: "runs mode requires one exact sample; mean mode returns all samples"
                        .into(),
                });
            }
            let result = source
                .signals(
                    dataset,
                    chromosome.clone(),
                    start,
                    end,
                    params.sample.clone(),
                )
                .await?;
            let envelope = envelope(&result.report, mode).field(
                "region",
                json!({"chromosome": chromosome, "start":start, "end":end}),
            );
            if let Some(sample) = params.sample {
                let status = if result.runs.is_some() {
                    "indexed"
                } else {
                    "no_catalog_entry"
                };
                let strand = dataset.strand(&sample);
                Ok(envelope
                    .summary(format!(
                        "{sample} signal on Dmel {chromosome}:{start}..{end} ({status})."
                    ))
                    .field("sample", json!(sample))
                    .field("strand", json!(strand))
                    .field("status", json!(status))
                    .field("runs", json!(result.runs.unwrap_or_default()))
                    .finish())
            } else {
                Ok(envelope
                    .summary(format!(
                        "RNA-seq signal for {} samples on Dmel {chromosome}:{start}..{end}.",
                        result.signals.len()
                    ))
                    .field("subsets", json!(result.subsets))
                    .field("signals", json!(result.signals))
                    .finish())
            }
        }
        .await;
        Ok(complete(TOOL, started, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_site_windows_accept_only_bounded_release_references() {
        let references = BTreeMap::from([
            ("Y".to_string(), 20),
            ("mitochondrion_genome".to_string(), 7),
        ]);
        assert_eq!(
            validate_window("y", 20, 20, 1, Some(&references))
                .unwrap()
                .chromosome,
            "Y"
        );
        assert!(validate_window("mitochondrion_genome", 7, 7, 1, Some(&references)).is_ok());
        assert!(validate_window("mitochondrion_genome", 8, 8, 1, Some(&references)).is_err());
        assert!(validate_window("unlisted", 1, 1, 1, Some(&references)).is_err());
        assert!(validate_window("Y", 1, 1, 1, None).is_err());
    }

    #[test]
    fn validates_r6_signal_intervals() {
        let mut request: SignalParams =
            serde_json::from_value(json!({"chromosome":"2l","start":1,"end":MAX_SPAN})).unwrap();
        assert_eq!(request.interval(None).unwrap().0, "2L");
        request.end = Some(MAX_SPAN + 1);
        assert_eq!(request.interval(None).unwrap_err().code(), "limit_exceeded");
        request.end = Some(23_513_713);
        assert_eq!(request.interval(None).unwrap_err().code(), "invalid_input");
        request.end = Some(1);
        request.start = Some(0);
        assert_eq!(request.interval(None).unwrap_err().code(), "invalid_input");
        request.start = Some(2);
        assert_eq!(request.interval(None).unwrap_err().code(), "invalid_input");
        assert!(
            serde_json::from_value::<SignalParams>(json!({
                "chromosome":"2L", "start":1, "end":1, "unexpected":true
            }))
            .is_err()
        );
        request.chromosome = Some("Y".into());
        assert_eq!(request.interval(None).unwrap_err().code(), "invalid_input");
    }
}
