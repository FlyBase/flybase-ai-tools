use crate::{
    backends::interaction_network::{Graph, NetworkMode, TOOL},
    error::{ToolError, ToolResult},
    output::{Envelope, complete},
    server::FlyBaseServer,
};
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeSet, HashSet};

const MAX_SELECTION: usize = 100;
const MAX_PAGE: usize = 500;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InteractionNetworkParams {
    /// Submit 1 to 100 exact FBgn gene or FBal allele IDs of one class, including repeats.
    #[schemars(length(min = 1, max = 100))]
    pub ids: Option<Vec<String>>,
    /// physical is for genes. enhancement, suppression, and enhancement_suppression support genes or alleles.
    pub mode: Option<NetworkMode>,
    /// Website graph depth, 0 to 2. Omit for automatic expansion.
    /// For one record, explicit 1 and 2 both scan additional neighbors. Use 0 to skip that scan.
    /// Multiple selected records use depth 0.
    #[schemars(range(max = 2))]
    pub depth: Option<u8>,
    /// Exact phenotype feature label from the features map of an unfiltered single-record network.
    /// Expands through statements with that feature at every depth. Omit for an unrestricted network.
    #[schemars(length(min = 1, max = 512))]
    pub feature: Option<String>,
    /// Zero-based edge offset from next_offset. Resend the same selection, mode, depth, feature and expected_release.
    pub offset: Option<usize>,
    /// The release returned with the first page. Required for a positive offset.
    pub expected_release: Option<String>,
    /// Whole edges per page, from 1 to 500 (default 100).
    #[schemars(range(min = 1, max = 500))]
    pub limit: Option<usize>,
    /// Return the native graph modes and eligible classes without looking up records.
    pub list_options: Option<bool>,
}

fn invalid(arg: &'static str, message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
}

fn not_configured() -> ToolError {
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "the FlyBase interaction network index is unavailable for this release".into(),
    }
}

fn selected(ids: Vec<String>, mode: NetworkMode) -> ToolResult<Vec<String>> {
    if !(1..=MAX_SELECTION).contains(&ids.len()) {
        return Err(invalid(
            "ids",
            "submit 1 to 100 exact FlyBase record IDs including repeats",
        ));
    }
    let prefix = ids[0].get(..4).unwrap_or_default();
    if !matches!(prefix, "FBgn" | "FBal")
        || ids.iter().any(|id| {
            !id.strip_prefix(prefix)
                .is_some_and(|s| s.len() == 7 && s.bytes().all(|b| b.is_ascii_digit()))
        })
    {
        return Err(invalid("ids", "use exact FBgn or FBal IDs of one class"));
    }
    if mode == NetworkMode::Physical && prefix != "FBgn" {
        return Err(invalid(
            "mode",
            "physical interaction networks require FBgn gene IDs",
        ));
    }
    let mut seen = HashSet::new();
    Ok(ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect())
}

fn page(
    envelope: Envelope,
    graph: Graph,
    ids: Vec<String>,
    mode: NetworkMode,
    feature: Option<String>,
    offset: usize,
    limit: usize,
) -> ToolResult<CallToolResult> {
    let total = graph.edges.len();
    if offset > total {
        return Err(invalid(
            "offset",
            "offset exceeds the interaction edge count",
        ));
    }
    let edges: Vec<_> = graph.edges.iter().skip(offset).take(limit).collect();
    let page_ids: BTreeSet<_> = edges
        .iter()
        .flat_map(|edge| [&edge.from, &edge.to])
        .collect();
    let nodes: Vec<_> = page_ids
        .into_iter()
        .map(|id| {
            let role = if graph.query.contains(id) {
                "query"
            } else if graph.nearest.contains(id) {
                "primary"
            } else {
                "secondary"
            };
            json!({"id":id,"role":role})
        })
        .collect();
    let next = offset + edges.len();
    let has_more = next < total;
    let envelope = if let Some(feature) = feature {
        envelope.field("feature", json!(feature))
    } else {
        envelope
    };
    envelope
        .summary(format!(
            "{total} FlyBase interaction edges across {} network nodes.",
            graph.nodes.len()
        ))
        .link(
            "interaction_browser",
            "https://flybase.org/cgi-bin/get_interactions.pl".into(),
        )
        .field("mode", json!(mode))
        .field("record_class", json!(&ids[0][..4]))
        .field("selected_ids", json!(ids))
        .field("depth", json!(graph.depth))
        .field("node_count", json!(graph.nodes.len()))
        .field("edge_count", json!(total))
        .field("offset", json!(offset))
        .field("edges", json!(edges))
        .field("nodes", json!(nodes))
        .field("features", json!(graph.features))
        .field("has_more", json!(has_more))
        .field("next_offset", json!(has_more.then_some(next)))
        .finish_with_truncation(|_| {
            Err(ToolError::LimitExceeded {
                tool: TOOL,
                message:
                    "the interaction network page exceeds the response limit; request fewer edges"
                        .into(),
            })
        })
}

#[tool_router(router = tool_router_interaction_network, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "interaction_network",
        description = "Build a FlyBase Interaction Browser network from selected genes or alleles. Use list_options=true for eligible classes, modes and phenotype feature filter availability. Physical protein-protein networks use genes. Enhancement, suppression, and combined genetic networks use either genes or alleles. Use exact IDs of one class. Omit depth for the website's automatic depth. Multiple selected records use depth zero. Each edge has from, to, and effect (ppi, enh, or sup). Protein edges are undirected. Genetic edges point from the enhancer or suppressor to the affected record. The response includes a full edge count, effective depth, and query or neighbor roles for nodes on the returned edge page. For a single record, features gives unfiltered phenotype term counts in the initial interaction statements. To restrict graph expansion, copy one exact label from features to feature. Both the initial and additional neighbor scans use statements annotated with that label. Follow next_offset for more edges and pass the first page release as expected_release. For supporting observations and references, use get_interactions."
    )]
    pub async fn interaction_network(
        &self,
        Parameters(p): Parameters<InteractionNetworkParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = std::time::Instant::now();
        let result = async {
            let envelope = Envelope::new(TOOL, &self.release);
            if p.list_options.unwrap_or(false) {
                if p.ids.is_some()
                    || p.mode.is_some()
                    || p.depth.is_some()
                    || p.feature.is_some()
                    || p.offset.is_some()
                    || p.expected_release.is_some()
                    || p.limit.is_some()
                {
                    return Err(invalid(
                        "list_options",
                        "use without graph inputs or paging",
                    ));
                }
                let options: Vec<_> = NetworkMode::OPTIONS
                    .iter()
                    .map(|&mode| {
                        let classes = if mode == NetworkMode::Physical {
                            &["FBgn"][..]
                        } else {
                            &["FBgn", "FBal"][..]
                        };
                        json!({"mode":mode,"record_classes":classes})
                    })
                    .collect();
                return Ok(envelope
                    .summary("Available FlyBase interaction network modes.")
                    .field("options", json!(options))
                    .field("available", json!(self.interaction_network.is_some()))
                    .field(
                        "feature_filter_available",
                        json!(
                            self.interaction_network
                                .as_ref()
                                .is_some_and(|index| index.feature_filter_available)
                        ),
                    )
                    .finish());
            }
            let mode = p
                .mode
                .ok_or_else(|| invalid("mode", "choose a mode from list_options"))?;
            let ids = selected(p.ids.unwrap_or_default(), mode)?;
            if p.depth.is_some_and(|depth| depth > 2) {
                return Err(invalid("depth", "use a depth from 0 to 2"));
            }
            let depth = p.depth;
            let feature = p.feature;
            if feature.as_ref().is_some_and(|label| {
                label.trim().is_empty()
                    || label.chars().count() > 512
                    || label.chars().any(char::is_control)
            }) {
                return Err(invalid(
                    "feature",
                    "copy a phenotype feature label of up to 512 characters from the features map",
                ));
            }
            let offset = p.offset.unwrap_or(0);
            match p.expected_release.as_deref() {
                Some(release) if release != self.release => {
                    return Err(invalid(
                        "expected_release",
                        "the FlyBase release changed; restart the graph from the first page",
                    ));
                }
                None if offset > 0 => {
                    return Err(invalid(
                        "expected_release",
                        "use the release returned on the first page when continuing a graph",
                    ));
                }
                _ => {}
            }
            let limit = p.limit.unwrap_or(100);
            if !(1..=MAX_PAGE).contains(&limit) {
                return Err(invalid("limit", "request between 1 and 500 edges per page"));
            }
            let index = self
                .interaction_network
                .clone()
                .ok_or_else(not_configured)?;
            let permit = self.limits.interaction_network(TOOL).await?;
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let graph = index.graph(&ids, mode, depth, feature.as_deref())?;
                page(envelope, graph, ids, mode, feature, offset, limit)
            })
            .await
            .map_err(|e| {
                tracing::error!(tool = TOOL, %e, "interaction network worker failed");
                not_configured()
            })?
        }
        .await;
        Ok(complete(TOOL, started, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{backends::interaction_network::NetworkEdge, limits::MAX_JSON_BYTES};

    #[test]
    fn rejects_mixed_inputs_and_bounds_submissions_before_deduplication() {
        let first = "FBgn0000001".to_string();
        let second = "FBgn0000002".to_string();
        let allele = "FBal0000001".to_string();
        assert!(
            selected(
                vec![first.clone(); MAX_SELECTION + 1],
                NetworkMode::Physical
            )
            .is_err()
        );
        assert!(
            selected(
                vec![first.clone(), allele.clone()],
                NetworkMode::Enhancement
            )
            .is_err()
        );
        assert!(selected(vec![allele], NetworkMode::Physical).is_err());
        assert_eq!(
            selected(
                vec![second.clone(), first.clone(), second.clone()],
                NetworkMode::Physical
            )
            .unwrap(),
            [second, first]
        );
    }

    #[test]
    fn maximal_edge_page_and_feature_counts_fit_the_envelope() {
        let ids: Vec<_> = (0..MAX_SELECTION).map(|i| format!("FBgn{i:07}")).collect();
        let mut graph = Graph {
            query: ids.iter().cloned().collect(),
            ..Graph::default()
        };
        for i in 0..=MAX_PAGE {
            let from = format!("FBgn{:07}", 2 * i);
            let to = format!("FBgn{:07}", 2 * i + 1);
            graph.nodes.extend([from.clone(), to.clone()]);
            graph.edges.insert(NetworkEdge {
                from,
                to,
                effect: "ppi",
            });
        }
        graph.features.insert("x".repeat(65_520), 99_999_999);
        let result = page(
            Envelope::new(TOOL, "FB2026_03"),
            graph,
            ids,
            NetworkMode::Physical,
            None,
            0,
            MAX_PAGE,
        )
        .unwrap();
        let body = result.structured_content.unwrap();
        assert_eq!(body["edges"].as_array().unwrap().len(), MAX_PAGE);
        assert_eq!(body["nodes"].as_array().unwrap().len(), 2 * MAX_PAGE);
        assert_eq!(body["next_offset"], MAX_PAGE);
        assert_eq!(body["truncated"], false);
        assert!(serde_json::to_vec(&body).unwrap().len() < MAX_JSON_BYTES);
    }
}
