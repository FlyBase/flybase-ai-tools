//! Page the ordinary QueryBuilder editor's bounded native suggestion list.
use super::{Envelope, TOOL, ToolError, ToolResult, clamp_limit, field_catalog, invalid, paged};
use crate::{backends::quicksearch_suggestions::MAX_SUGGESTIONS, server::FlyBaseServer};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldAutocompleteRequest {
    /// Original website dataset code, such as fbgn or fbrf.
    #[schemars(length(min = 1, max = 32))]
    pub dataset: String,
    /// Exact qualified website_field marked autocomplete_available in field_catalog.
    #[schemars(length(min = 1, max = 160))]
    pub field: String,
    /// Text typed in the ordinary editor, up to 200 UTF-8 bytes.
    #[schemars(length(max = 200))]
    pub context: String,
}

impl FieldAutocompleteRequest {
    pub(super) async fn respond(
        self,
        server: &FlyBaseServer,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> ToolResult<CallToolResult> {
        let dataset = field_catalog::website_field_dataset(
            &server.release,
            &self.dataset,
            &self.field,
            "field_autocomplete.dataset",
            "field_autocomplete.field",
        )?;
        if self.context.len() > 200 || self.context.chars().any(char::is_control) {
            return Err(invalid(
                "field_autocomplete.context",
                "use at most 200 UTF-8 bytes of single-line editor text",
            ));
        }
        let store = server.query_field_autocomplete.as_deref().ok_or_else(|| {
            ToolError::BackendUnavailable {
                tool: TOOL,
                message: "the release QueryBuilder autocomplete index is unavailable".into(),
            }
        })?;
        if !store.supports(&self.field) {
            return Err(invalid(
                "field_autocomplete.field",
                "the ordinary editor autocomplete is unavailable for this field in the release index",
            ));
        }
        let limit = clamp_limit(limit).min(MAX_SUGGESTIONS as i64);
        let offset = i64::from(offset.unwrap_or_default());
        let _permit = server.limits.light(TOOL).await?;
        let found = store.lookup(self.field.clone(), self.context).await?;
        let total = found.values.len();
        let choices: Vec<_> = found
            .values
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .collect();
        let length = choices.len();
        Ok(paged(
            Envelope::new(TOOL, &server.release)
                .summary(format!("{total} QueryBuilder editor suggestions."))
                .field("dataset", json!(dataset))
                .field("website_field", json!(self.field))
                .field("suggestions", json!(choices))
                .field("source_truncated", json!(found.source_truncated))
                .field("offset", json!(offset))
                .field("limit", json!(limit)),
            total as i64,
            offset,
            length,
        ))
    }
}
