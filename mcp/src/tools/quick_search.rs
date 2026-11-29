//! Protein-domain and family search using FlyBase's normal, release-checked form.
use crate::{
    backends::website,
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, complete},
    server::FlyBaseServer,
};
use moka::future::Cache;
use reqwest::{Response, StatusCode, header};
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

const TOOL: &str = "quick_search";
const DOMAIN_FORM: &str = "https://flybase.org/cgi-bin/uniquery.pl";
const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_IDS: usize = 50_000;
const EMPTY_TITLE: &str = r#"<span id="page-name">No matches</span>"#;
const EMPTY_HEADING: &str = concat!(
    "<h3>Your query produced no matches&lt;p&gt;Please try ",
    "&lt;a href=&quot;/static_pages/search/site_search.html&quot;&gt;Site Search&lt;/a&gt;</h3>",
);
type DomainIds = Arc<Vec<String>>;
type DomainCache = Cache<(String, String), DomainIds>;
static DOMAINS: LazyLock<DomainCache> = LazyLock::new(|| {
    DomainCache::builder()
        .max_capacity(16 * 1024 * 1024)
        .weigher(|key: &(String, String), ids: &DomainIds| {
            (256 + key.0.len() + key.1.len() + ids.len() * 48) as u32
        })
        .time_to_live(Duration::from_secs(120))
        .build()
});

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum QuickMode {
    ProteinDomain,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuickParams {
    /// protein_domain searches annotated domains and protein families in D. melanogaster genes.
    pub mode: QuickMode,
    /// InterPro accession, domain signature or UniProt protein family name. A wildcard may accompany text.
    pub query: String,
    /// Hits per page (default 25, maximum 100).
    pub limit: Option<u32>,
    /// Number of IDs to skip. Continue using next_offset.
    pub offset: Option<u32>,
}

fn unavailable(msg: &str) -> ToolError {
    website::unavailable(TOOL, msg)
}
fn query_text(raw: &str) -> ToolResult<&str> {
    let q = raw.trim();
    if raw.chars().any(char::is_control)
        || q.chars().count() > 512
        || !q.chars().any(char::is_alphanumeric)
    {
        return Err(ToolError::InvalidInput { tool: TOOL, arg: "query", message: "enter a domain or family containing letters or digits, up to 512 characters without control characters".into() });
    }
    Ok(q)
}

fn gene_id(id: &str) -> bool {
    id.strip_prefix("FBgn")
        .is_some_and(|n| n.len() == 7 && n.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Deserialize)]
struct Count {
    count: usize,
}
#[derive(Deserialize)]
struct HitList {
    ids: Vec<String>,
    counts: BTreeMap<String, Count>,
}

fn domain_ids(html: &str, release: &str) -> ToolResult<Vec<String>> {
    website::check_release(TOOL, html, release)?;
    let invalid = || unavailable("unrecognized FlyBase domain-search result");
    let marker = "var FlyBaseHitList = ";
    let empty = html.contains(EMPTY_TITLE)
        && html.contains(EMPTY_HEADING)
        && html.trim_end().ends_with("</html>");
    let Some((_, tail)) = html.split_once(marker) else {
        return if empty { Ok(vec![]) } else { Err(invalid()) };
    };
    if html.contains(EMPTY_TITLE) || html.contains(EMPTY_HEADING) || tail.contains(marker) {
        return Err(invalid());
    }
    let mut json = serde_json::Deserializer::from_str(tail).into_iter::<HitList>();
    let list = json.next().and_then(Result::ok).ok_or_else(invalid)?;
    if !tail[json.byte_offset()..].trim_start().starts_with(';')
        || list.ids.is_empty()
        || list.counts.get("FBgn").map(|c| c.count) != Some(list.ids.len())
        || list.counts.iter().any(|(k, c)| k != "FBgn" && c.count != 0)
        || !list.ids.iter().all(|id| gene_id(id))
        || !list.ids.windows(2).all(|w| w[0] < w[1])
    {
        return Err(invalid());
    }
    if list.ids.len() > MAX_IDS {
        return Err(ToolError::LimitExceeded {
            tool: TOOL,
            message: "more than 50,000 matching genes; narrow the search".into(),
        });
    }
    Ok(list.ids)
}

async fn html_body(response: Response) -> ToolResult<String> {
    if !response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("text/html"))
    {
        return Err(unavailable("expected an HTML result from FlyBase"));
    }
    website::body(TOOL, response, MAX_BODY).await
}

fn single_report(location: Option<&str>) -> ToolResult<String> {
    location
        .and_then(|v| v.strip_prefix("/reports/"))
        .filter(|id| gene_id(id))
        .map(str::to_owned)
        .ok_or_else(|| unavailable("unexpected FlyBase report redirect"))
}

async fn load_domains(query: &str, release: &str) -> ToolResult<DomainIds> {
    let client = website::client(TOOL)?;
    let response = client
        .post(DOMAIN_FORM)
        .form(&[
            ("tab", "PD_tab"),
            ("fld", "fbgn-INTERPRO_DOMAINS"),
            ("field", "INTERPRO_DOMAINS"),
            ("db", "fbgn"),
            ("target", "fbgn"),
            ("species", "Dmel"),
            ("INTERPRO", query),
        ])
        .send()
        .await
        .map_err(|_| unavailable("could not reach FlyBase domain search"))?;
    let ids = if response.status() == StatusCode::FOUND {
        let id = single_report(
            response
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok()),
        )?;
        let report = client
            .get(format!("https://flybase.org/reports/{id}"))
            .send()
            .await
            .map_err(|_| unavailable("could not reach FlyBase gene report"))?;
        let html = html_body(report).await?;
        website::check_release(TOOL, &html, release)?;
        if !html.contains(&format!("<link rel=\"canonical\" href=\"/reports/{id}\"")) {
            return Err(unavailable("could not verify FlyBase gene report identity"));
        }
        vec![id]
    } else {
        domain_ids(&html_body(response).await?, release)?
    };
    Ok(Arc::new(ids))
}

#[tool_router(router = tool_router_quick_search, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "quick_search",
        description = "Find D. melanogaster genes by InterPro domain ID, signature name or UniProt protein family using FlyBase QuickSearch. Set mode to protein_domain. Returns the exact matching gene IDs in website order with a total and paged results. Pass the IDs to batch_download to export gene fields."
    )]
    pub async fn quick_search(
        &self,
        Parameters(p): Parameters<QuickParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let result = async {
            let query = query_text(&p.query)?;
            let ids = match p.mode {
                QuickMode::ProteinDomain => DOMAINS
                    .try_get_with((self.release.clone(), query.to_owned()), async {
                        let _permit = self.limits.website(TOOL).await?;
                        load_domains(query, &self.release).await
                    })
                    .await
                    .map_err(|e| (*e).clone())?,
            };
            let offset = p.offset.unwrap_or(0) as usize;
            let limit = clamp_limit(p.limit) as usize;
            let start = offset.min(ids.len());
            let end = (start + limit).min(ids.len());
            Ok(Envelope::new(TOOL, &self.release)
                .summary(format!(
                    "{} matching D. melanogaster genes; returning {}.",
                    ids.len(),
                    end - start
                ))
                .field("mode", json!("protein_domain"))
                .field("query", json!(query))
                .field("species", json!("Dmel"))
                .field("data_class", json!("gene"))
                .field("total", json!(ids.len()))
                .field("offset", json!(offset))
                .field("next_offset", json!((end < ids.len()).then_some(end)))
                .field("ids", json!(&ids[start..end]))
                .finish())
        }
        .await;
        Ok(complete(TOOL, started, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERSION: &str =
        "<strong id=\"release\">version FB2026_03, released September 17</strong>";
    const LIST: &str = r#"var FlyBaseHitList = {"counts":{"FBgn":{"count":2}},"ids":["FBgn0001085","FBgn0003444"]};"#;

    #[test]
    fn verified_membership_or_explicit_empty() {
        let check = |body: &str| domain_ids(&format!("{VERSION}{body}"), "FB2026_03");
        assert_eq!(check(LIST).unwrap(), ["FBgn0001085", "FBgn0003444"]);
        assert!(
            check(&format!("{EMPTY_TITLE}{EMPTY_HEADING}</html>"))
                .unwrap()
                .is_empty()
        );
        for bad in [
            String::new(),
            "<h3>Your query produced no matches&lt;p&gt;".into(),
            format!("{EMPTY_TITLE}{EMPTY_HEADING}"),
            format!("{LIST}{EMPTY_TITLE}"),
            format!("{EMPTY_HEADING}</html>"),
            LIST.replace("count\":2", "count\":1"),
            LIST.replace("0003444", "0001085"),
            LIST.replace("0001085", "9999999"),
            LIST.replace("FBgn0003444", "FBal0003444"),
            LIST.replace(';', ""),
            format!("{VERSION}{LIST}"),
            format!("{LIST}{LIST}"),
        ] {
            assert!(check(&bad).is_err(), "{bad}");
        }
        assert!(domain_ids(&format!("{VERSION}{LIST}"), "FB2026_04").is_err());
    }

    #[test]
    fn only_relative_canonical_singletons_and_meaningful_queries() {
        assert_eq!(
            single_report(Some("/reports/FBgn0004889")).unwrap(),
            "FBgn0004889"
        );
        for location in [
            None,
            Some("https://other/reports/FBgn0004889"),
            Some("/reports/FBgn0004889?q=1"),
            Some("/reports/FBal0000001"),
        ] {
            assert!(single_report(location).is_err());
        }
        assert_eq!(
            query_text(" Zinc finger, RING-type ").unwrap(),
            "Zinc finger, RING-type"
        );
        assert!(query_text("IPR000539*").is_ok());
        for bad in ["", "  ", "*", "abc\nde"] {
            assert!(query_text(bad).is_err());
        }
    }
}
