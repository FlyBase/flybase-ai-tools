//! Shared transport for fixed first-party FlyBase website requests.
pub(crate) mod markup;

use crate::error::{ToolError, ToolResult};
use reqwest::{Client, Response, header};
use std::{path::Path, sync::LazyLock, time::Duration};

fn client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .user_agent("FlyBase-MCP/website")
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(25))
        .redirect(reqwest::redirect::Policy::none())
}

static CLIENT: LazyLock<Result<Client, reqwest::Error>> =
    LazyLock::new(|| client_builder().build());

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

/// Only these three operations have a private website service contract.
pub(crate) enum SearchEndpoint {
    Homologs,
    CuratedExpression,
    ExpressionDrivers,
}

static SEARCH_SOCKET: LazyLock<Result<Option<Client>, ()>> = LazyLock::new(|| {
    std::env::var_os("FLYBASE_WEBSITE_SEARCH_SOCKET")
        .map(|path| socket_client(Path::new(&path)))
        .transpose()
});

fn socket_client(path: &Path) -> Result<Client, ()> {
    if !path.is_absolute() {
        return Err(());
    }
    #[cfg(unix)]
    {
        client_builder()
            .no_proxy()
            .http1_only()
            .unix_socket(path.to_owned())
            .build()
            .map_err(|_| ())
    }
    #[cfg(not(unix))]
    Err(())
}

impl SearchEndpoint {
    pub(crate) fn url(&self) -> &'static str {
        match self {
            Self::Homologs => "https://flybase.org/cgi-bin/orthosearch.pl",
            Self::CuratedExpression => "https://flybase.org/cgi-bin/exprsearch.pl",
            Self::ExpressionDrivers => "https://flybase.org/api/v1.0.7/expression/tools",
        }
    }

    pub(crate) fn request(
        &self,
        tool: &'static str,
        query: Option<&str>,
    ) -> ToolResult<reqwest::RequestBuilder> {
        let socket = SEARCH_SOCKET.as_ref().map_err(|_| {
            unavailable(tool, "FlyBase website search socket configuration invalid")
        })?;
        match socket {
            Some(local) => Ok(self.build_request(local, query, true)),
            None => Ok(self.build_request(client(tool)?, query, false)),
        }
    }

    fn build_request(
        &self,
        client: &Client,
        query: Option<&str>,
        local: bool,
    ) -> reqwest::RequestBuilder {
        let mut url = url::Url::parse(self.url()).expect("fixed FlyBase search URL");
        if local {
            // HTTP travels only inside the Unix socket. Keep the canonical Host for the handler.
            url.set_scheme("http").expect("fixed HTTP URL");
        }
        match self {
            Self::ExpressionDrivers => {
                url.set_query(query);
                client.get(url)
            }
            Self::Homologs | Self::CuratedExpression => client.post(url),
        }
    }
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

#[cfg(all(test, unix))]
mod service_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn socket_preserves_request_and_does_not_follow_redirects() {
        let directory = std::env::temp_dir().join(format!("mcp-socket-{}", rand::random::<u64>()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("search.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let service = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).await.unwrap();
                request.push(byte[0]);
                assert!(request.len() < 4096);
            }
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            String::from_utf8(request).unwrap()
        });
        let local = socket_client(&path).unwrap();
        let response = SearchEndpoint::ExpressionDrivers
            .build_request(&local, Some("gene=A%2BB"), true)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        let received = service.await.unwrap();
        assert!(received.starts_with("GET /api/v1.0.7/expression/tools?gene=A%2BB HTTP/1.1\r\n"));
        assert!(
            received
                .to_ascii_lowercase()
                .contains("\r\nhost: flybase.org\r\n")
        );
        assert!(socket_client(Path::new("relative.sock")).is_err());
        std::fs::remove_dir_all(directory).unwrap();
        assert!(
            SearchEndpoint::Homologs
                .build_request(&local, None, true)
                .send()
                .await
                .is_err()
        );
        let request = SearchEndpoint::CuratedExpression
            .build_request(client("test").unwrap(), None, false)
            .build()
            .unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://flybase.org/cgi-bin/exprsearch.pl"
        );
    }
}
