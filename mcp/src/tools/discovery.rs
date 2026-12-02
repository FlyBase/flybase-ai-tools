//! Public MCP tool `find_capabilities`: local hybrid search over FlyBase MCP tools, report
//! sections, Batch Download fields/files, and expression/genomic options.

use crate::{
    error::ToolError,
    output::{Envelope, complete},
    server::FlyBaseServer,
};
use rmcp::{
    handler::server::wrapper::Parameters,
    model::CallToolResult,
    schemars::{self, JsonSchema},
    tool, tool_router,
};
use serde::Deserialize;
use serde_json::json;
use std::time::Instant;

const TOOL: &str = "find_capabilities";
const MAX_QUERY_CHARS: usize = 512;

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FindCapabilitiesParams {
    /// Plain-language research task or FlyBase data question (1 to 512 characters), e.g.
    /// "find human genes that experimentally rescue a fly mutant" or "list adult cell-type expression".
    /// Describe the task rather than pasting raw DNA/protein sequences or long identifier lists.
    pub query: String,
    /// Optional exact category filter. Omit unless narrowing results to a known category returned
    /// by a previous call.
    pub category: Option<String>,
    /// Maximum capability matches to return (1 to 5, default 5).
    #[schemars(range(min = 1, max = 5))]
    pub limit: Option<u32>,
}

#[tool_router(router = tool_router_discovery, vis = "pub(crate)")]
impl FlyBaseServer {
    #[tool(
        name = "find_capabilities",
        description = "Find which FlyBase MCP tool, report section, Batch Download field/file, or expression/genomic option answers a research task. Pass a short plain-language question (1-512 chars) and get up to 5 matching capabilities with their exact tool names, fixed selector arguments, required caller inputs, and limits. Runs 100% locally inside FlyBase with no external AI calls. Use this to discover specialized options when you are unsure which tool or selector to call; use `resolve`, `search`, `validate_ids`, `get_report`, and other direct tools to fetch FlyBase biological records."
    )]
    pub async fn find_capabilities(
        &self,
        Parameters(p): Parameters<FindCapabilitiesParams>,
    ) -> CallToolResult {
        let started = Instant::now();
        let res = self.run_find_capabilities(p).await;
        complete(TOOL, started, res)
    }
}

impl FlyBaseServer {
    async fn run_find_capabilities(
        &self,
        p: FindCapabilitiesParams,
    ) -> crate::error::ToolResult<CallToolResult> {
        run_find_capabilities_with(self.discovery.clone(), &self.limits, &self.release, p).await
    }
}

async fn run_find_capabilities_with(
    discovery: Option<std::sync::Arc<crate::backends::discovery::DiscoveryIndex>>,
    limits: &crate::limits::Limits,
    release: &str,
    p: FindCapabilitiesParams,
) -> crate::error::ToolResult<CallToolResult> {
    let query = p.query.trim().to_string();
    if query.is_empty() {
        return Err(ToolError::InvalidInput {
            tool: TOOL,
            arg: "query",
            message: "supply a plain-language question of 1 to 512 characters".into(),
        });
    }
    if query.chars().count() > MAX_QUERY_CHARS {
        return Err(ToolError::InvalidInput {
            tool: TOOL,
            arg: "query",
            message: format!(
                "query exceeds {MAX_QUERY_CHARS} characters; describe the task concisely rather than pasting sequences or ID lists"
            ),
        });
    }
    let limit = match p.limit {
        None => 5usize,
        Some(n) if (1..=5).contains(&n) => n as usize,
        Some(_) => {
            return Err(ToolError::InvalidInput {
                tool: TOOL,
                arg: "limit",
                message: "limit must be between 1 and 5".into(),
            });
        }
    };

    let Some(index) = discovery else {
        crate::telemetry::record_discovery_call("unconfigured", "unconfigured");
        return Err(ToolError::BackendUnavailable {
            tool: TOOL,
            message: "capability discovery index is not configured on this server; call the direct FlyBase tools listed by tools/list".into(),
        });
    };

    let category = match p
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(cat) => {
            let matched = index
                .categories()
                .iter()
                .find(|c| c.eq_ignore_ascii_case(cat))
                .cloned();
            match matched {
                Some(exact) => Some(exact),
                None => {
                    return Err(ToolError::InvalidInput {
                        tool: TOOL,
                        arg: "category",
                        message: format!(
                            "unknown category; available categories: {}",
                            index.categories().join(", ")
                        ),
                    });
                }
            }
        }
    };

    // Acquire the bounded discovery permit before spawning blocking work and hold it for
    // the entire inference duration so concurrent callers cannot saturate Tokio's blocking pool.
    let permit = limits.discovery(TOOL).await?;
    let outcome = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        index.search(&query, category.as_deref(), limit)
    })
    .await
    .map_err(|_| {
        crate::telemetry::capture_backend_error(
            TOOL,
            "discovery",
            "backend_unavailable",
            "capability embedding inference error",
            None,
            None,
        );
        ToolError::BackendUnavailable {
            tool: TOOL,
            message: "capability discovery worker interrupted; retry or call direct tools".into(),
        }
    })?;

    crate::telemetry::record_discovery_call(outcome.mode.as_str(), outcome.status);

    build_discovery_response(release, &outcome)
}

fn build_discovery_response(
    release: &str,
    outcome: &crate::backends::discovery::SearchOutcome,
) -> crate::error::ToolResult<CallToolResult> {
    let matches_json: Vec<serde_json::Value> = outcome.matches.iter().map(hit_to_json).collect();
    let summary = if outcome.status == "no_match" {
        "No close FlyBase MCP capability matched this request. Rephrase the FlyBase biological task, omit any category filter, or inspect tools/list directly.".to_string()
    } else {
        let names: Vec<String> = outcome
            .matches
            .iter()
            .map(|h| format!("{} ({})", h.card.tool, h.card.title))
            .collect();
        format!(
            "Found {} matching FlyBase capabilities ({}): {}. Pass the listed fixed_selectors together with your record IDs or query values.",
            matches_json.len(),
            outcome.mode.as_str(),
            names.join("; ")
        )
    };

    // Shrink only by dropping whole trailing capability matches so fixed_selectors are never altered.
    Envelope::new(TOOL, release)
        .summary(summary)
        .field("status", json!(outcome.status))
        .field("retrieval_mode", json!(outcome.mode.as_str()))
        .field("matches", json!(matches_json))
        .finish_with_truncation(|body| {
            let Some(arr) = body.get_mut("matches").and_then(|v| v.as_array_mut()) else {
                return Ok(false);
            };
            if arr.len() <= 1 {
                return Ok(false);
            }
            arr.pop();
            Ok(true)
        })
}

fn hit_to_json(hit: &crate::backends::discovery::SearchHit) -> serde_json::Value {
    json!({
        "capability_id": hit.card.key,
        "title": hit.card.title,
        "category": hit.card.category,
        "tool": hit.card.tool,
        "fixed_selectors": hit.card.selectors,
        "input_scope": hit.card.input_scope,
        "description": hit.card.description,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backends::discovery::{CapabilityCard, DiscoveryIndex};
    use crate::limits::Limits;
    use sha2::{Digest, Sha256};
    use std::collections::HashSet;
    use std::sync::Arc;

    fn build_temp_index() -> (std::path::PathBuf, Arc<DiscoveryIndex>) {
        let dir = std::env::temp_dir().join(format!(
            "fb_tool_disc_{}_{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let cards = vec![
            CapabilityCard {
                key: "tool.get_orthologs".into(),
                title: "Find human orthologs via DIOPT".into(),
                category: "Homology and disease".into(),
                tool: "get_orthologs".into(),
                selectors: json!({}),
                input_scope: "gene symbol or FBgn".into(),
                description: "Find DIOPT orthologs across human and model organisms.".into(),
                topics: vec!["orthologs".into(), "DIOPT".into()],
                shape: "dedicated tool".into(),
            },
            CapabilityCard {
                key: "batch.fasta".into(),
                title: "Batch Download sequences".into(),
                category: "Reports and exports".into(),
                tool: "batch_download".into(),
                selectors: json!({"mode": "precomputed_files", "files": ["dmel_transcripts"]}),
                input_scope: "FBgn".into(),
                description: "Retrieve release export rows for transcripts.".into(),
                topics: vec!["sequences".into()],
                shape: "precomputed rows".into(),
            },
        ];
        let cat_bytes = serde_json::to_vec_pretty(&cards).unwrap();
        std::fs::write(dir.join("catalog.json"), &cat_bytes).unwrap();
        let cat_sha = format!("{:x}", Sha256::digest(&cat_bytes));
        let manifest = json!({
            "schema_version": 1,
            "release": "FB_TEST",
            "model": "lexical-only",
            "dim": 0,
            "record_count": cards.len(),
            "alpha": 0.7,
            "min_cosine_threshold": 0.56,
            "catalog_sha256": cat_sha,
        });
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let tools: HashSet<String> = ["get_orthologs", "batch_download"]
            .into_iter()
            .map(String::from)
            .collect();
        let idx = DiscoveryIndex::load(&dir, "FB_TEST", &tools, None).unwrap();
        (dir, Arc::new(idx))
    }

    #[tokio::test]
    async fn validates_query_limit_category_and_unconfigured_state() {
        let limits = Limits::new();

        // Unconfigured server returns backend_unavailable
        let err = run_find_capabilities_with(
            None,
            &limits,
            "FB_TEST",
            FindCapabilitiesParams {
                query: "human orthologs".into(),
                category: None,
                limit: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), "backend_unavailable");

        let (dir, idx) = build_temp_index();

        // Empty query rejected
        let err = run_find_capabilities_with(
            Some(idx.clone()),
            &limits,
            "FB_TEST",
            FindCapabilitiesParams {
                query: "   ".into(),
                category: None,
                limit: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), "invalid_input");

        // Oversized query (> 512 chars) rejected
        let err = run_find_capabilities_with(
            Some(idx.clone()),
            &limits,
            "FB_TEST",
            FindCapabilitiesParams {
                query: "a".repeat(513),
                category: None,
                limit: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), "invalid_input");

        // Limit 0 and 6 rejected
        for bad_limit in [0, 6] {
            let err = run_find_capabilities_with(
                Some(idx.clone()),
                &limits,
                "FB_TEST",
                FindCapabilitiesParams {
                    query: "orthologs".into(),
                    category: None,
                    limit: Some(bad_limit),
                },
            )
            .await
            .unwrap_err();
            assert_eq!(err.code(), "invalid_input");
        }

        // Unknown category rejected without echoing caller's string
        let err = run_find_capabilities_with(
            Some(idx.clone()),
            &limits,
            "FB_TEST",
            FindCapabilitiesParams {
                query: "orthologs".into(),
                category: Some("SECRET_QUERY_TOKEN_XYZ".into()),
                limit: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), "invalid_input");
        assert!(!err.to_string().contains("SECRET_QUERY_TOKEN_XYZ"));

        // Valid matched query returns expected capability card
        let ok = run_find_capabilities_with(
            Some(idx.clone()),
            &limits,
            "FB_TEST",
            FindCapabilitiesParams {
                query: "DIOPT human orthologs".into(),
                category: Some("homology and disease".into()),
                limit: Some(2),
            },
        )
        .await
        .expect("valid search");
        let sc = ok.structured_content.expect("structured content");
        assert_eq!(sc["status"], "matched");
        assert_eq!(sc["matches"][0]["tool"], "get_orthologs");

        // Unmatched lexical query returns no_match
        let miss = run_find_capabilities_with(
            Some(idx),
            &limits,
            "FB_TEST",
            FindCapabilitiesParams {
                query: "sourdough bread recipe".into(),
                category: None,
                limit: Some(5),
            },
        )
        .await
        .expect("no_match is still Ok envelope");
        let sc = miss.structured_content.expect("structured content");
        assert_eq!(sc["status"], "no_match");
        assert!(sc["matches"].as_array().unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(start_paused = true)]
    async fn discovery_permit_applies_backpressure_when_busy() {
        let (dir, idx) = build_temp_index();
        let limits = Limits::new();
        let _held = limits.discovery(TOOL).await.unwrap();
        let err = run_find_capabilities_with(
            Some(idx),
            &limits,
            "FB_TEST",
            FindCapabilitiesParams {
                query: "DIOPT orthologs".into(),
                category: None,
                limit: Some(5),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code(), "backend_unavailable");
        assert!(err.to_string().contains("server busy"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_discovery_response_truncates_whole_matches_preserving_selectors() {
        use crate::backends::discovery::{RetrievalMode, SearchHit, SearchOutcome};
        let huge_desc = "d".repeat(90_000);
        let selectors = json!({"mode": "precomputed_files", "files": ["a", "b", "c", "d"]});
        let hits: Vec<SearchHit> = (0..4)
            .map(|i| SearchHit {
                card: CapabilityCard {
                    key: format!("card.{i}"),
                    title: format!("Card {i}"),
                    category: "Reports".into(),
                    tool: "batch_download".into(),
                    selectors: selectors.clone(),
                    input_scope: "FBgn".into(),
                    description: huge_desc.clone(),
                    topics: vec![],
                    shape: "rows".into(),
                },
                score: 1.0 - (i as f32) * 0.1,
            })
            .collect();
        let outcome = SearchOutcome {
            status: "matched",
            mode: RetrievalMode::Hybrid,
            matches: hits,
        };
        let res = build_discovery_response("FB_TEST", &outcome).expect("response builds");
        let sc = res.structured_content.expect("structured content");
        assert_eq!(sc["truncated"], json!(true));
        let arr = sc["matches"].as_array().unwrap();
        assert!(
            arr.len() < 4 && !arr.is_empty(),
            "got {} matches",
            arr.len()
        );
        for item in arr {
            assert_eq!(item["fixed_selectors"], selectors);
        }
    }
}
