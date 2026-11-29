use super::{
    invalid, limit_error, page_limit, page_start, record_id_class, unavailable, with_paging,
};
use crate::{
    backends::reference_ris::ReferenceRis,
    error::{ToolError, ToolResult},
    limits::{MAX_BATCH, MAX_JSON_BYTES},
    output::{Envelope, complete},
    server::FlyBaseServer,
};
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const TOOL: &str = "export_reference_citations";
const MAX_PAGE: usize = 100;
const FRAGMENT_BYTES: usize = 32 * 1024;
const _: () = assert!(FRAGMENT_BYTES * 6 + 4096 <= MAX_JSON_BYTES);

#[derive(Deserialize, Serialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct CitationParams {
    /// Up to 500 exact FBrf identifiers. The first occurrence of a repeated ID is retained.
    pub ids: Option<Vec<String>>,
    /// Zero-based offset in the unique input IDs. Continue with next_offset.
    pub offset: Option<usize>,
    /// Maximum input IDs per ordinary page, from 1 to 100 (default 25).
    pub limit: Option<usize>,
    /// Pass 0 with one ID and no offset or limit to start retrieving an oversized citation in UTF-8 fragments.
    pub ris_offset: Option<usize>,
    /// Supply the returned ris_sha256 for every fragment after offset 0.
    pub ris_sha256: Option<String>,
    /// Return format and release availability.
    pub list_options: Option<bool>,
}

fn source_record(index: &ReferenceRis, id: &str) -> ToolResult<Option<String>> {
    index.get(id).map_err(|error| {
        tracing::error!(tool = TOOL, %error, "release citation read failed");
        unavailable(TOOL, "could not read the release citation index")
    })
}

fn citation_page(
    index: &ReferenceRis,
    env: Envelope,
    ids: &[String],
    offset: usize,
    limit: usize,
) -> ToolResult<CallToolResult> {
    let mut ids_exported = Vec::new();
    let mut missing_ids = Vec::new();
    let mut doc = String::new();
    let mut bytes = 4096 + limit * 32;
    for id in ids.iter().skip(offset).take(limit) {
        let Some(record) = source_record(index, id)? else {
            missing_ids.push(id);
            continue;
        };
        bytes += json!(record).to_string().len();
        if bytes > MAX_JSON_BYTES {
            if ids_exported.is_empty() && missing_ids.is_empty() {
                let resume = if offset + 1 < ids.len() {
                    format!(
                        " Then resume the original selection with offset={}.",
                        offset + 1
                    )
                } else {
                    String::new()
                };
                return Err(limit_error(
                    TOOL,
                    format!(
                        "The citation for {id} is larger than a response page. Pass only this ID with ris_offset=0 to retrieve it in pieces.{resume}"
                    ),
                ));
            }
            break;
        }
        doc.push_str(&record);
        ids_exported.push(id);
    }
    let count = ids_exported.len() + missing_ids.len();
    let env = env
        .summary(format!(
            "Exported {} reference citation(s).",
            ids_exported.len()
        ))
        .field("total", json!(ids.len()))
        .field("ids_exported", json!(ids_exported))
        .field("missing_ids", json!(missing_ids))
        .field("ris", json!(doc));
    Ok(with_paging(env, offset, count, ids.len()).finish())
}

fn fragment(record: &str, offset: usize) -> ToolResult<(&str, usize)> {
    if offset >= record.len() || !record.is_char_boundary(offset) {
        return Err(invalid(
            TOOL,
            "ris_offset",
            "use 0 to start or the returned next_ris_offset",
        ));
    }
    let mut end = (offset + FRAGMENT_BYTES).min(record.len());
    while !record.is_char_boundary(end) {
        end -= 1;
    }
    Ok((&record[offset..end], end))
}

fn citation_fragment(
    index: &ReferenceRis,
    env: Envelope,
    id: &str,
    offset: usize,
    expected_sha256: Option<&str>,
) -> ToolResult<CallToolResult> {
    let record = source_record(index, id)?.ok_or_else(|| ToolError::NotFound {
        tool: TOOL,
        message: format!("no release citation was found for {id}"),
    })?;
    let sha256 = format!("{:x}", Sha256::digest(record.as_bytes()));
    if expected_sha256.is_some_and(|expected| expected != sha256) {
        return Err(invalid(
            TOOL,
            "ris_sha256",
            "citation content changed; restart with ris_offset=0",
        ));
    }
    let (text, end) = fragment(&record, offset)?;
    Ok(env
        .summary(format!("Returned a citation fragment for {id}."))
        .field("id", json!(id))
        .field("ris_offset", json!(offset))
        .field("ris_bytes", json!(record.len()))
        .field("ris_sha256", json!(sha256))
        .field(
            "next_ris_offset",
            json!((end < record.len()).then_some(end)),
        )
        .field("ris_fragment", json!(text))
        .finish())
}

#[tool_router(router = tool_router_reference_citations, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "export_reference_citations",
        description = "Export selected FlyBase references as Citation Manager RIS for EndNote, Zotero, or other reference managers. Submit exact FBrf IDs. The RIS text uses the release's publication types, ordered authors, identifiers, notes, title, year and journal data. Ordinary pages preserve whole records in selected order and list missing IDs. Save the returned ris strings in order to flybase.ris. Pass next_offset with the same IDs to continue. For a citation larger than a page, pass that single ID with ris_offset=0, then use next_ris_offset and the original ris_sha256 to retrieve and concatenate the remaining ris_fragment strings."
    )]
    pub async fn export_reference_citations(
        &self,
        Parameters(p): Parameters<CitationParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = std::time::Instant::now();
        Ok(complete(
            TOOL,
            started,
            self.export_reference_citations_impl(p).await,
        ))
    }
}

impl FlyBaseServer {
    async fn export_reference_citations_impl(
        &self,
        p: CitationParams,
    ) -> ToolResult<CallToolResult> {
        let env = Envelope::new(TOOL, &self.release)
            .field("format", json!("ris"))
            .field("filename", json!("flybase.ris"))
            .field(
                "media_type",
                json!("application/x-Research-Info-Systems; charset=utf-8"),
            );
        if p.list_options.unwrap_or(false) {
            return Ok(env
                .summary("Citation Manager RIS export.")
                .field("available", json!(self.reference_ris.is_some()))
                .finish());
        }
        let input = p.ids.unwrap_or_default();
        if input.is_empty()
            || input
                .iter()
                .any(|id| id.len() != 11 || record_id_class(id) != Some("FBrf"))
        {
            return Err(invalid(
                TOOL,
                "ids",
                "provide exact reference IDs such as FBrf0259457",
            ));
        }
        if input.len() > MAX_BATCH {
            return Err(limit_error(
                TOOL,
                format!("select up to {MAX_BATCH} references per call"),
            ));
        }
        let mut seen = HashSet::new();
        let ids: Vec<_> = input
            .into_iter()
            .filter(|id| seen.insert(id.clone()))
            .collect();
        let offset = p.offset.unwrap_or(0);
        let limit = page_limit(TOOL, p.limit, MAX_PAGE)?;
        page_start(TOOL, offset, ids.len())?;
        if p.ris_offset.is_some() && (ids.len() != 1 || p.limit.is_some() || p.offset.is_some()) {
            return Err(invalid(
                TOOL,
                "ris_offset",
                "choose one ID and omit offset and limit",
            ));
        }
        match (p.ris_offset, p.ris_sha256.as_deref()) {
            (None, Some(_)) => return Err(invalid(TOOL, "ris_sha256", "requires ris_offset")),
            (Some(offset), None) if offset > 0 => {
                return Err(invalid(
                    TOOL,
                    "ris_sha256",
                    "supply the digest returned with the first fragment",
                ));
            }
            (Some(_), Some(digest))
                if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                return Err(invalid(
                    TOOL,
                    "ris_sha256",
                    "use the returned SHA-256 digest",
                ));
            }
            _ => {}
        }
        let index = self
            .reference_ris
            .clone()
            .ok_or_else(|| unavailable(TOOL, "the release citation index is unavailable"))?;
        let permit = self.limits.heavy(TOOL).await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match p.ris_offset {
                Some(offset) => {
                    citation_fragment(&index, env, &ids[0], offset, p.ris_sha256.as_deref())
                }
                None => citation_page(&index, env, &ids, offset, limit),
            }
        })
        .await
        .map_err(|error| {
            tracing::error!(tool = TOOL, %error, "reference RIS worker failed");
            unavailable(TOOL, "could not read the release citation index")
        })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn citation_fragments_keep_utf8_and_reassemble_exact_text() {
        let data = format!(
            "{}éÒ{}",
            "a".repeat(FRAGMENT_BYTES - 1),
            "b".repeat(FRAGMENT_BYTES)
        );
        let mut offset = 0;
        let mut joined = String::new();
        while offset < data.len() {
            let (text, end) = fragment(&data, offset).unwrap();
            assert!(text.len() <= FRAGMENT_BYTES);
            joined.push_str(text);
            offset = end;
        }
        assert_eq!(joined, data);
        assert!(fragment(&data, FRAGMENT_BYTES).is_err());
    }
}
