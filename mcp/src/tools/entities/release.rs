use super::{EntitiesParams, EntityClass};
use crate::{
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, report_link},
    report::cvterm::canonical_term_id,
    server::FlyBaseServer,
};
use rmcp::model::CallToolResult;
use serde_json::json;
use tokio::sync::OwnedSemaphorePermit;

const TOOL: &str = "entities_for_term";

fn invalid(arg: &'static str, message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
}

pub(super) async fn list(
    server: &FlyBaseServer,
    p: EntitiesParams,
    permit: OwnedSemaphorePermit,
) -> ToolResult<CallToolResult> {
    let class = match p.data_class {
        EntityClass::Gene => "FBgn",
        EntityClass::GeneGroup => "FBgg",
        EntityClass::Image => "FBim",
        _ => {
            return Err(invalid(
                "data_class",
                "published membership supports gene, gene_group, and image",
            ));
        }
    };
    if p.species.is_some() {
        return Err(invalid(
            "species",
            "published membership has no species filter",
        ));
    }
    let additional = p.additional_term_ids.unwrap_or_default();
    if additional.len() > 7 {
        return Err(invalid(
            "additional_term_ids",
            "provide at most seven additional term IDs",
        ));
    }
    let mut roots = Vec::new();
    for raw in std::iter::once(p.term_id).chain(additional) {
        let term = raw.trim();
        let canonical = (term.len() <= 64)
            .then(|| canonical_term_id(term))
            .flatten()
            .ok_or_else(|| {
                invalid(
                    "term_id",
                    "provide vocabulary IDs such as FBbt:00000004 or GO:0007219",
                )
            })?;
        if !roots.contains(&canonical) {
            roots.push(canonical);
        }
    }
    let include = p.include_descendants.unwrap_or(true);
    let offset = i64::from(p.offset.unwrap_or(0));
    if offset > 200_000 {
        return Err(invalid(
            "offset",
            "offset exceeds the 200,000-association release lookup limit",
        ));
    }
    let limit = clamp_limit(p.limit);
    let index = server
        .term_memberships
        .clone()
        .ok_or_else(|| ToolError::BackendUnavailable {
            tool: TOOL,
            message: "published term membership data are unavailable on this server".into(),
        })?;
    let (roots, page) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        index
            .page(&roots, include, class, limit, offset)
            .map(|page| (roots, page))
    })
    .await
    .map_err(|error| {
        tracing::error!(tool=TOOL, %error, "published membership lookup interrupted");
        ToolError::BackendUnavailable {
            tool: TOOL,
            message: "published term membership temporarily unavailable".into(),
        }
    })??;
    let entities: Vec<_> = page.members.into_iter().map(|m| json!({
        "id": m.id, "link": report_link(&m.id), "matching_terms": m.matching_terms, "example_matching_term": m.example_term
    })).collect();
    let next = offset + entities.len() as i64;
    let more = next < page.total;
    Ok(Envelope::new(TOOL, &server.release)
        .summary(format!(
            "{} published {} membership(s) across {} vocabulary term(s).",
            page.total,
            p.data_class.label(),
            page.nodes
        ))
        .field("source", json!("release_memberships"))
        .field("term_ids", json!(roots))
        .field("data_class", json!(p.data_class))
        .field("include_descendants", json!(include))
        .field(
            "traversal",
            json!(if include {
                "published_child_graph"
            } else {
                "direct"
            }),
        )
        .field("terms_examined", json!(page.nodes))
        .field("total", json!(page.total))
        .field("entities", json!(entities))
        .field("offset", json!(offset))
        .field("has_more", json!(more))
        .field("next_offset", json!(more.then_some(next)))
        .finish())
}
