//! Public read-only Fast-Track Your Paper status for one resolved publication.
use crate::{
    backends::website,
    error::{ToolError, ToolResult},
};
use serde::Deserialize;
use serde_json::{Value, json};

const TOOL: &str = "get_report";
const APP: &str = "https://flybase.org/submission/publication";
const QUERY: &str = "query PaperStatus($id: String!) { pubs: searchPubs(terms: $id, first: 10) { totalCount nodes { uniquename curationStatus hasSubmission type { name } } } }";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Paper {
    uniquename: String,
    // A null status is meaningful. A missing field indicates an incomplete response.
    curation_status: Value,
    has_submission: bool,
    #[serde(rename = "type")]
    kind: PaperType,
}

#[derive(Deserialize)]
struct PaperType {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Papers {
    total_count: usize,
    nodes: Vec<Paper>,
}

#[derive(Deserialize)]
struct Data {
    pubs: Papers,
}

#[derive(Deserialize)]
struct Response {
    data: Option<Data>,
    errors: Option<Vec<Value>>,
}

fn unavailable() -> ToolError {
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "could not verify the live Fast-Track Your Paper status".into(),
    }
}

fn decode(id: &str, body: &str) -> ToolResult<Value> {
    let response: Response = serde_json::from_str(body).map_err(|_| unavailable())?;
    if response.errors.is_some_and(|errors| !errors.is_empty()) {
        return Err(unavailable());
    }
    let papers = response.data.ok_or_else(unavailable)?.pubs;
    if papers.nodes.len() != papers.total_count.min(10) {
        return Err(unavailable());
    }
    let mut exact = papers.nodes.into_iter().filter(|p| p.uniquename == id);
    let result = match exact.next() {
        Some(p)
            if exact.next().is_none()
                && (p.curation_status.is_null() || p.curation_status.is_string()) =>
        {
            json!({"listed":true,"publication_type":p.kind.name,"curation_status":p.curation_status,
                   "has_submission":p.has_submission,"selectable_in_picker":p.curation_status.is_null()})
        }
        None if papers.total_count <= 10 => json!({"listed":false}),
        _ => return Err(unavailable()),
    };
    Ok(
        json!({"source":"Fast-Track Your Paper","source_url":APP,"scope":"live public publication picker","publication":result}),
    )
}

pub(crate) async fn status(id: &str) -> ToolResult<Value> {
    let response = website::client(TOOL)?
        .post("https://flybase.org/submission/publication/graphql")
        .json(&json!({"query":QUERY,"operationName":"PaperStatus","variables":{"id":id}}))
        .send()
        .await
        .map_err(|error| {
            tracing::warn!(%error, "could not reach the public paper picker");
            crate::telemetry::capture_backend_error(
                TOOL,
                "website",
                "backend_unavailable",
                "FlyBase website transport error",
                None,
                None,
            );
            unavailable()
        })?;
    website::check_content_type(TOOL, &response, "application/json")?;
    decode(id, &website::body(TOOL, response, 32768).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_id_and_nullable_picker_status_are_independent_of_submissions() {
        let body = r#"{"data":{"pubs":{"totalCount":2,"nodes":[{"uniquename":"other","curationStatus":"user","hasSubmission":true,"type":{"name":"note"}},{"uniquename":"FBrf0209657","curationStatus":null,"hasSubmission":false,"type":{"name":"paper"}}]}}}"#;
        let got = decode("FBrf0209657", body).unwrap();
        assert_eq!(got["publication"]["selectable_in_picker"], true);
        assert_eq!(got["publication"]["has_submission"], false);
        assert_eq!(
            decode("absent", body).unwrap()["publication"],
            json!({"listed":false})
        );
        assert!(
            decode(
                "absent",
                &body.replace("\"totalCount\":2", "\"totalCount\":20")
            )
            .is_err()
        );
        assert!(decode("FBrf0209657", &body.replace("\"curationStatus\":null,", "")).is_err());
        assert!(decode("FBrf0209657", r#"{"errors":[{"message":"unavailable"}]}"#).is_err());
    }
}
