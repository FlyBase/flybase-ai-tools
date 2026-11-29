use crate::{
    backends::quicksearch_suggestions::{MAX_SUGGESTIONS, SuggestionScope, TOOL, unavailable},
    error::ToolError,
    output::{Envelope, complete},
    server::FlyBaseServer,
};
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use std::time::Instant;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SuggestionParams {
    /// Text being entered into a QuickSearch field. A single character is sufficient.
    pub query: String,
    /// Choose the suggestion dictionary for gene symbols, protein domains, a GO branch, or reference authors, journals or publication types.
    pub scope: SuggestionScope,
}

#[tool_router(router = tool_router_quicksearch_suggestions, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "quick_search_suggestions",
        description = "Suggest text for a FlyBase QuickSearch field using the release dictionary. Choose gene_symbol, protein_domain, a GO branch, reference_author, reference_journal or reference_type. Returns up to 22 suggestions in website order. Submit a chosen term to quick_search to find matching records."
    )]
    pub async fn quicksearch_suggestions(
        &self,
        Parameters(p): Parameters<SuggestionParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let result = async {
            if p.query.trim().is_empty()
                || p.query.len() > 512
                || p.query.chars().any(char::is_control)
            {
                return Err(ToolError::InvalidInput {
                    tool: TOOL,
                    arg: "query",
                    message: "enter up to 512 bytes of nonempty text without control characters"
                        .into(),
                });
            }
            let index = self
                .quicksearch_suggestions
                .as_ref()
                .ok_or_else(|| unavailable("QuickSearch suggestion index is not configured"))?;
            let query = p.query;
            let suggestions = index.lookup(p.scope, query.clone()).await?;
            Ok(Envelope::new(TOOL, &self.release)
                .summary(format!("{} QuickSearch suggestions.", suggestions.len()))
                .field("scope", json!(p.scope))
                .field("query", json!(query))
                .field("suggestions", json!(suggestions))
                .field("max_suggestions", json!(MAX_SUGGESTIONS))
                .finish())
        }
        .await;
        Ok(complete(TOOL, started, result))
    }
}
