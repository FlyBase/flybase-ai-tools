use crate::{
    backends::rnaseq_region::{SignalDataset, TOOL},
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
use std::time::Instant;

const MAX_SPAN: i64 = 100_000;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SignalParams {
    /// Dmel chromosome arm. Supported arms are 2L, 2R, 3L, 3R, X and 4.
    chromosome: String,
    /// First base of the region, 1-based and inclusive.
    start: i64,
    /// Last base of the region, inclusive. The maximum span is 100,000 bases.
    end: i64,
    /// celniker_wiggle (developmental stages, default) or tissues_stranded.
    #[serde(default)]
    dataset: SignalDataset,
}

impl SignalParams {
    fn chromosome(&self) -> Result<String, ToolError> {
        let chromosome = self.chromosome.trim().to_ascii_uppercase();
        // Release 6 reference chromosome-arm lengths (dos Santos et al., 2015, Table 2).
        let length = match chromosome.as_str() {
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
        };
        if self.start < 1 || self.end < self.start || self.end > length {
            return Err(ToolError::InvalidInput {
                tool: TOOL,
                arg: "start/end",
                message: format!(
                    "use 1-based inclusive coordinates between 1 and {length}, with start <= end"
                ),
            });
        }
        if self.end - self.start + 1 > MAX_SPAN {
            return Err(ToolError::LimitExceeded {
                tool: TOOL,
                message: format!("region exceeds {MAX_SPAN} bases; narrow the interval"),
            });
        }
        Ok(chromosome)
    }
}

#[tool_router(router = tool_router_rnaseq_region, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "rnaseq_by_region",
        description = "Get mean modENCODE RNA-seq signal by sample for one Dmel Release 6 interval of up to 100,000 bases (1-based inclusive). Choose developmental stages (celniker_wiggle, default) or strand-specific tissues (tissues_stranded). Numeric zeros are reported explicitly. Samples without a catalog entry are omitted from signals."
    )]
    pub(crate) async fn rnaseq_by_region(
        &self,
        Parameters(params): Parameters<SignalParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let result = async {
            let chromosome = params.chromosome()?;
            let source =
                self.rnaseq_region
                    .as_ref()
                    .ok_or_else(|| ToolError::BackendUnavailable {
                        tool: TOOL,
                        message: "RNA-seq signal data are unavailable for this release or server"
                            .into(),
                    })?;
            let result = source
                .signals(params.dataset, chromosome.clone(), params.start, params.end)
                .await?;
            Ok(Envelope::new(TOOL, &self.release)
                .summary(format!(
                    "RNA-seq signal for {} samples on Dmel {chromosome}:{}..{}.",
                    result.signals.len(),
                    params.start,
                    params.end
                ))
                .link("dataset_report", report_link(&result.report))
                .field("dataset", json!(params.dataset))
                .field("species", json!("Dmel"))
                .field(
                    "region",
                    json!({
                        "chromosome": chromosome,
                        "start": params.start,
                        "end": params.end,
                    }),
                )
                .field("subsets", json!(result.subsets))
                .field("signals", json!(result.signals))
                .finish())
        }
        .await;
        Ok(complete(TOOL, started, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_r6_signal_intervals() {
        let mut request = SignalParams {
            chromosome: "2l".into(),
            start: 1,
            end: MAX_SPAN,
            dataset: SignalDataset::default(),
        };
        assert_eq!(request.chromosome().unwrap(), "2L");
        request.end += 1;
        assert_eq!(request.chromosome().unwrap_err().code(), "limit_exceeded");
        request.end = 23_513_713;
        assert_eq!(request.chromosome().unwrap_err().code(), "invalid_input");
        request.end = 1;
        request.start = 0;
        assert_eq!(request.chromosome().unwrap_err().code(), "invalid_input");
        request.start = 2;
        assert_eq!(request.chromosome().unwrap_err().code(), "invalid_input");
        assert!(
            serde_json::from_value::<SignalParams>(json!({
                "chromosome":"2L", "start":1, "end":1, "unexpected":true
            }))
            .is_err()
        );
        request.chromosome = "Y".into();
        assert_eq!(request.chromosome().unwrap_err().code(), "invalid_input");
    }
}
