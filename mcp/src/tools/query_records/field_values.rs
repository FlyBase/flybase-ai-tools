//! Browse the published dropdown for an original website QueryBuilder field.
use super::{Envelope, TOOL, ToolError, ToolResult, clamp_limit, field_catalog, invalid, paged};
use crate::server::FlyBaseServer;
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldValuesRequest {
    /// Original website dataset code, such as fbgn or fbrf.
    #[schemars(length(min = 1, max = 32))]
    pub dataset: String,
    /// Exact qualified website_field from field_catalog, such as fbgn-GO_MOLECULAR_FUNCTION.
    #[schemars(length(min = 1, max = 160))]
    pub field: String,
}

impl FieldValuesRequest {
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
            "field_values.dataset",
            "field_values.field",
        )?;
        let store =
            server
                .query_field_values
                .as_deref()
                .ok_or_else(|| ToolError::BackendUnavailable {
                    tool: TOOL,
                    message: "the release QueryBuilder popup index is unavailable".into(),
                })?;
        let menu = store.menu(dataset, &self.field).ok_or_else(|| {
            invalid(
                "field_values.field",
                "this website field has no ordinary QueryBuilder popup",
            )
        })?;
        let limit = clamp_limit(limit);
        let offset = i64::from(offset.unwrap_or_default());
        let _permit = server.limits.light(TOOL).await?;
        let values = store
            .page(dataset.to_owned(), self.field.clone(), offset, limit)
            .await?;
        let len = values.len();
        Ok(paged(
            Envelope::new(TOOL, &server.release)
                .summary(format!(
                    "{} choices in the website QueryBuilder popup.",
                    menu.choice_count
                ))
                .field("dataset", json!(dataset))
                .field("website_field", json!(self.field))
                .field("limit", json!(limit))
                .field("offset", json!(offset))
                .field("source_total", json!(menu.source_total))
                .field(
                    "dictionary_is_sampled",
                    json!(menu.choice_count < menu.source_total),
                )
                .field("values", json!(values)),
            menu.choice_count,
            offset,
            len,
        ))
    }
}
