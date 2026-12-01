use super::{filter::TOOL, invalid, limit_error, record_id_class, unavailable};
use crate::{backends::website, error::ToolResult};
use reqwest::{RequestBuilder, StatusCode};
use serde::Deserialize;
use std::collections::HashSet;

const URL: &str = "https://api.flybase.org/api/v1.0/fbrf/filter";
const MAX_RESPONSE_BYTES: usize = 128 * 1024;
pub(super) const MAX_QUERY_CHARS: usize = 256;

pub(super) fn validate<'a>(query: &'a str, ids: &[String]) -> ToolResult<&'a str> {
    if ids
        .iter()
        .any(|id| id.len() != 11 || record_id_class(id) != Some("FBrf"))
    {
        return Err(invalid(
            TOOL,
            "ids",
            "reference_query requires exact FBrf IDs",
        ));
    }
    if query.trim().is_empty()
        || query.chars().count() > MAX_QUERY_CHARS
        || query.chars().any(|ch| ch.is_ascii_control())
    {
        return Err(invalid(
            TOOL,
            "reference_query",
            format!("use 1 to {MAX_QUERY_CHARS} characters with no ASCII control characters"),
        ));
    }
    Ok(query.trim())
}

#[derive(Deserialize)]
struct NativeEnvelope {
    resultset: NativeResult,
}

#[derive(Deserialize)]
struct NativeResult {
    api_version: String,
    data_provider: String,
    data_version: String,
    result: [NativeSelection; 1],
}

#[derive(Deserialize)]
struct NativeSelection {
    query: String,
    filtered_ids: Vec<String>,
}

fn parse_selection(
    body: &str,
    release: &str,
    ids: &[String],
    query: &str,
) -> ToolResult<Vec<String>> {
    let unexpected = || unavailable(TOOL, "FlyBase returned an unexpected reference selection");
    let native = serde_json::from_str::<NativeEnvelope>(body)
        .map_err(|_| unexpected())?
        .resultset;
    if native.api_version != "1.0"
        || native.data_provider != "FlyBase"
        || native.data_version != release
    {
        return Err(unavailable(
            TOOL,
            "could not verify the FlyBase reference index release",
        ));
    }
    let [selection] = native.result;
    if selection.query != query {
        return Err(unexpected());
    }
    let mut matching: HashSet<_> = selection.filtered_ids.iter().map(String::as_str).collect();
    if matching.len() != selection.filtered_ids.len() {
        return Err(unexpected());
    }
    let ordered: Vec<_> = ids
        .iter()
        .filter(|id| matching.remove(id.as_str()))
        .cloned()
        .collect();
    if !matching.is_empty() {
        return Err(unexpected());
    }
    Ok(ordered)
}

pub(super) async fn lookup(release: &str, ids: &[String], query: &str) -> ToolResult<Vec<String>> {
    request(website::client(TOOL)?.post(URL), release, ids, query).await
}

async fn request(
    builder: RequestBuilder,
    release: &str,
    ids: &[String],
    query: &str,
) -> ToolResult<Vec<String>> {
    let response = builder
        .form(&[("ids", ids.join(",").as_str()), ("query", query)])
        .send()
        .await
        .map_err(|error| {
            tracing::warn!(%error, "FlyBase reference index request failed");
            unavailable(TOOL, "could not reach the FlyBase reference index")
        })?;
    if response.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return Err(limit_error(
            TOOL,
            "select fewer IDs for the FlyBase reference index",
        ));
    }
    website::check_content_type(TOOL, &response, "application/json")?;
    let body = website::body(TOOL, response, MAX_RESPONSE_BYTES).await?;
    parse_selection(&body, release, ids, query)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

    #[test]
    fn checks_membership_release_and_input_order() {
        let ids = [
            "FBrf0042038".into(),
            "FBrf0264170".into(),
            "FBrf0264159".into(),
        ];
        let mut value = json!({"resultset":{
            "api_version":"1.0", "data_provider":"FlyBase", "data_version":"FB2026_03",
            "result":[{"query":"Notch", "filtered_ids":["FBrf0264170", "FBrf0042038"]}]
        }});
        assert_eq!(
            parse_selection(&value.to_string(), "FB2026_03", &ids, "Notch").unwrap(),
            ids[..2]
        );
        assert!(parse_selection(&value.to_string(), "FB2026_04", &ids, "Notch").is_err());
        assert!(parse_selection(&value.to_string(), "FB2026_03", &ids, "Delta").is_err());
        for malformed in [
            json!(["FBrf0042038", "FBrf0042038"]),
            json!(["FBrf0000001"]),
        ] {
            value["resultset"]["result"][0]["filtered_ids"] = malformed;
            assert!(parse_selection(&value.to_string(), "FB2026_03", &ids, "Notch").is_err());
        }
        value["resultset"]["result"][0]["filtered_ids"] = json!([]);
        assert!(
            parse_selection(&value.to_string(), "FB2026_03", &ids, "Notch")
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn upstream_error_never_becomes_empty_selection() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503).set_body_json(json!({"error":"offline"})))
            .expect(1)
            .mount(&server)
            .await;
        let request = reqwest::Client::new().post(server.uri());
        let result = super::request(request, "FB2026_03", &["FBrf0042038".into()], "Notch").await;
        assert!(matches!(
            result,
            Err(crate::error::ToolError::BackendUnavailable { .. })
        ));
    }
}
