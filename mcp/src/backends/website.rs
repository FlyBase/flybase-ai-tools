//! Shared transport for fixed first-party FlyBase website requests.
pub(crate) mod markup;

use crate::error::{ToolError, ToolResult};
use reqwest::{Client, Response, header};
use std::{sync::LazyLock, time::Duration};

static CLIENT: LazyLock<Result<Client, reqwest::Error>> = LazyLock::new(|| {
    Client::builder()
        .user_agent("FlyBase-MCP/website")
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
        .build()
});

pub(crate) fn unavailable(tool: &'static str, message: &str) -> ToolError {
    ToolError::BackendUnavailable {
        tool,
        message: message.into(),
    }
}

pub(crate) fn client(tool: &'static str) -> ToolResult<&'static Client> {
    CLIENT
        .as_ref()
        .map_err(|_| unavailable(tool, "could not initialize FlyBase website client"))
}

pub(crate) fn check_content_type(
    tool: &'static str,
    response: &Response,
    expected: &str,
) -> ToolResult<()> {
    if response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case(expected))
    {
        return Ok(());
    }
    Err(unavailable(tool, "unexpected FlyBase website content type"))
}

/// Read a successful response inside the caller's decoded byte budget.
pub(crate) async fn body(
    tool: &'static str,
    response: Response,
    max_bytes: usize,
) -> ToolResult<String> {
    body_with_status(tool, response, max_bytes, reqwest::StatusCode::OK).await
}

/// Read a response with the exact status expected by the caller.
pub(crate) async fn body_with_status(
    tool: &'static str,
    mut response: Response,
    max_bytes: usize,
    expected: reqwest::StatusCode,
) -> ToolResult<String> {
    if response.status() != expected {
        return Err(unavailable(
            tool,
            "FlyBase website did not return a successful response",
        ));
    }
    let too_large = || ToolError::LimitExceeded {
        tool,
        message: "FlyBase website response exceeds the read limit; narrow the request".into(),
    };
    if response
        .content_length()
        .is_some_and(|len| len > max_bytes as u64)
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| unavailable(tool, "incomplete FlyBase website response"))?
    {
        if chunk.len() > max_bytes - bytes.len() {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes)
        .map_err(|_| unavailable(tool, "invalid text in FlyBase website response"))
}

pub(crate) fn check_release(tool: &'static str, html: &str, release: &str) -> ToolResult<()> {
    let mut markers = html.match_indices("<strong id=\"release\">version ");
    if let Some((i, marker)) = markers.next()
        && markers.next().is_none()
        && html[i + marker.len()..]
            .split_once(',')
            .is_some_and(|(version, _)| version == release)
    {
        return Ok(());
    }
    Err(unavailable(
        tool,
        "could not verify the FlyBase website release",
    ))
}
