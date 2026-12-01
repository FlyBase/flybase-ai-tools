use super::GetTermParams;
use crate::{
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, cv_term_link, report_link},
    server::FlyBaseServer,
};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::OwnedSemaphorePermit;

const TOOL: &str = "get_term";

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum AnnotationView {
    /// Named exact-term posting fields with record counts by FlyBase record class.
    DirectFields,
    /// Exact-term statement groups, including compound and qualified annotation headings.
    Statements,
    /// Page report IDs from one annotation_key and record_class returned by the other views.
    Records,
    /// Chado GO gene annotation rows, including publications, evidence, qualifiers and NOT polarity.
    GoEvidence,
}

pub(super) async fn view(
    server: &FlyBaseServer,
    p: GetTermParams,
    term: String,
    resolved_from: Option<String>,
    view: AnnotationView,
    permit: OwnedSemaphorePermit,
) -> ToolResult<CallToolResult> {
    let selection = if matches!(view, AnnotationView::Records) {
        let key = p
            .annotation_key
            .filter(|key| !key.is_empty() && key.len() <= 1024)
            .ok_or_else(|| {
                invalid(
                    "annotation_key",
                    "provide an annotation_key from direct_fields or statements",
                )
            })?;
        let class = p
            .record_class
            .filter(|class| {
                class
                    .strip_prefix("FB")
                    .is_some_and(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_lowercase()))
            })
            .ok_or_else(|| {
                invalid(
                    "record_class",
                    "provide an exact FlyBase class code from record_counts, such as FBgn or FBig",
                )
            })?;
        Some((key, class))
    } else {
        if p.annotation_key.is_some() || p.record_class.is_some() {
            return Err(invalid(
                "annotation_view",
                "annotation_key and record_class apply to the records view",
            ));
        }
        None
    };
    let limit = clamp_limit(p.limit);
    let offset = i64::from(p.offset.unwrap_or_default());
    let index = server
        .term_memberships
        .clone()
        .ok_or_else(|| unavailable("published term annotations are unavailable on this server"))?;
    let query_term = term.clone();
    let lookup = selection.clone();
    let (total, field, rows) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if let Some((key, class)) = lookup {
            let (total, ids) =
                index.annotation_records(&query_term, &key, &class, limit, offset)?;
            let rows: Vec<_> = ids
                .iter()
                .map(|id| json!({"id": id, "link": report_link(id)}))
                .collect();
            Ok((total, "records", json!(rows)))
        } else {
            let (kind, field) = match view {
                AnnotationView::DirectFields => ("field", "direct_fields"),
                _ => ("statement", "statements"),
            };
            let (total, rows) = index.annotation_groups(&query_term, kind, limit, offset)?;
            Ok((total, field, json!(rows)))
        }
    })
    .await
    .map_err(|error| {
        tracing::error!(tool = TOOL, %error, "published annotation lookup interrupted");
        unavailable("published term annotations temporarily unavailable")
    })??;
    let next = offset + rows.as_array().expect("annotation rows").len() as i64;
    let mut response = Envelope::new(TOOL, &server.release)
        .summary(format!("{term} has {total} published {field} result(s)."))
        .link("term", cv_term_link(&term))
        .field("id", json!(term))
        .field("source", json!("release_annotation_catalog"))
        .field("annotation_view", json!(view))
        .field(field, rows)
        .field("total", json!(total))
        .field("offset", json!(offset))
        .field("next_offset", json!((next < total).then_some(next)));
    if let Some((key, class)) = selection {
        response = response
            .field("annotation_key", json!(key))
            .field("record_class", json!(class));
    }
    if let Some(input) = resolved_from {
        response = response.field("resolved_from", json!(input));
    }
    response.finish_with_truncation(|_| Err(ToolError::LimitExceeded {
        tool: TOOL, message: "the complete annotation page exceeds the response limit; request fewer rows or a narrower selection".into(),
    }))
}

pub(super) fn invalid(arg: &'static str, message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
}

fn unavailable(message: &str) -> ToolError {
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: message.into(),
    }
}
