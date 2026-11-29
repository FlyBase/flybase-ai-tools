//! Gene Ontology term search through the FlyBase QuickSearch form.
use super::{QuickParams, TOOL, invalid, unavailable};
use crate::{
    backends::website,
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::Envelope,
    server::FlyBaseServer,
};
use moka::future::Cache;
use regex::Regex;
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::{Arc, LazyLock},
    time::Duration,
};

const GO_FORM: &str = "https://flybase.org/cgi-bin/fbcvquery.pl";
const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_TERMS: usize = 50_000;
const TABLE: &str = r#"<table class="table table-condensed table-hover small">"#;
const TERM_TITLE: &str = "<title>FlyBase Matching CV terms</title>";
const EMPTY_TITLE: &str = "<title>FlyBase Error</title>";
const EMPTY_PREFIX: &str = "<h3>Your CVterms query '";

static COUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"&nbsp;([0-9]+) (?:match|matches) &nbsp;</td>").expect("valid count pattern")
});
static ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\A<tr><td>&nbsp;GO:([0-9]{7}) </td><td>&nbsp;<a href="/cgi-bin/cvreport\.pl\?rel=is_a&id=GO%3A([0-9]{7})">"#,
    )
    .expect("valid vocabulary row pattern")
});

#[derive(Clone, Copy, Default, Deserialize, Serialize, JsonSchema, Eq, PartialEq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum GoAspect {
    #[default]
    All,
    MolecularFunction,
    BiologicalProcess,
    CellularComponent,
}

impl GoAspect {
    fn field(self) -> &'static str {
        match self {
            Self::All => "cv-GO",
            Self::MolecularFunction => "cv-molecular_function",
            Self::BiologicalProcess => "cv-biological_process",
            Self::CellularComponent => "cv-cellular_component",
        }
    }
}

type GoIds = Arc<Vec<String>>;
type GoCache = Cache<(String, GoAspect, String), GoIds>;
static GO_TERMS: LazyLock<GoCache> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(16 * 1024 * 1024)
        .weigher(|key: &(String, GoAspect, String), ids: &GoIds| {
            (256 + key.0.len() + key.2.len() + ids.len() * 48) as u32
        })
        .time_to_live(Duration::from_secs(120))
        .build()
});

fn go_query(raw: &str) -> ToolResult<&str> {
    let query = raw.trim();
    if raw.chars().any(char::is_control)
        || query.len() > 512
        || query.contains(['{', '}', '\\'])
        || !query.chars().any(char::is_alphanumeric)
        || matches!(query, "0" | "start" | "none")
    {
        return Err(invalid(
            "query",
            "enter a GO term or accession containing letters or digits, up to 512 UTF-8 bytes",
        ));
    }
    Ok(query)
}

fn parse_ids(html: &str, query: &str, release: &str) -> ToolResult<Vec<String>> {
    website::check_release(TOOL, html, release)?;
    let invalid_response = || unavailable("unrecognized FlyBase Gene Ontology search result");
    if !html.trim_end().ends_with("</html>") {
        return Err(invalid_response());
    }
    if html.contains(EMPTY_TITLE) && !html.contains(TABLE) {
        // Match the query echo using the website's HTML text escaping.
        let escaped = query
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;");
        if html.matches(EMPTY_PREFIX).count() == 1
            && html.contains(&format!(
                "{EMPTY_PREFIX}{escaped}' produced no matches</h3>"
            ))
        {
            return Ok(Vec::new());
        }
        return Err(invalid_response());
    }

    let (intro, table) = html.split_once(TABLE).ok_or_else(invalid_response)?;
    if !intro.contains(TERM_TITLE) || table.contains(TABLE) {
        return Err(invalid_response());
    }
    let (rows, _) = table.split_once("</table>").ok_or_else(invalid_response)?;
    let (header, mut data) = rows.split_once("</tr>").ok_or_else(invalid_response)?;
    if !header.starts_with("<tr ")
        || !header.contains("<th>&nbsp;CV ID&nbsp;</th>")
        || !header.contains("<th>&nbsp;CV term&nbsp;</th>")
        || header.contains("<td")
    {
        return Err(invalid_response());
    }
    let count = COUNT
        .captures(intro)
        .and_then(|matched| matched[1].parse::<usize>().ok())
        .filter(|count| *count > 0)
        .ok_or_else(invalid_response)?;
    if count > MAX_TERMS {
        return Err(ToolError::LimitExceeded {
            tool: TOOL,
            message: "more than 50,000 matching GO terms; narrow the search".into(),
        });
    }
    let mut ids = Vec::with_capacity(count);
    let mut seen = BTreeSet::new();
    data = data.trim_start();
    while !data.is_empty() {
        let (row, remaining) = data.split_once("</tr>").ok_or_else(invalid_response)?;
        let matched = ROW.captures(row).ok_or_else(invalid_response)?;
        let accession = matched.get(1).ok_or_else(invalid_response)?.as_str();
        if accession != &matched[2]
            || !seen.insert(accession)
            || row[matched.get(0).unwrap().end()..].contains("<tr")
            || ids.len() == count
        {
            return Err(invalid_response());
        }
        ids.push(format!("GO:{accession}"));
        data = remaining.trim_start();
    }
    if ids.len() != count {
        return Err(invalid_response());
    }
    Ok(ids)
}

async fn load_go(query: &str, aspect: GoAspect, release: &str) -> ToolResult<GoIds> {
    let response = website::client(TOOL)?
        .post(GO_FORM)
        .form(&[("tab", "GO_tab"), ("fld", aspect.field()), ("GO", query)])
        .send()
        .await
        .map_err(|_| unavailable("could not reach FlyBase Gene Ontology search"))?;
    website::check_content_type(TOOL, &response, "text/html")?;
    let html = website::body(TOOL, response, MAX_BODY).await?;
    parse_ids(&html, query, release).map(Arc::new)
}

pub(super) async fn search(server: &FlyBaseServer, p: &QuickParams) -> ToolResult<CallToolResult> {
    if p.record_class.is_some()
        || p.result_classes.is_some()
        || p.species_categories.is_some()
        || p.has_reference_fields()
    {
        return Err(invalid(
            "mode",
            "go searches GO terms by query and GO aspect",
        ));
    }
    let query = go_query(p.query.as_deref().unwrap_or_default())?;
    let aspect = p.go_aspect.unwrap_or_default();
    let ids = GO_TERMS
        .try_get_with((server.release.clone(), aspect, query.to_owned()), async {
            let _permit = server.limits.website(TOOL).await?;
            load_go(query, aspect, &server.release).await
        })
        .await
        .map_err(|error| (*error).clone())?;
    let offset = p.offset.unwrap_or(0) as usize;
    let start = offset.min(ids.len());
    let end = (start + clamp_limit(p.limit) as usize).min(ids.len());
    Ok(Envelope::new(TOOL, &server.release)
        .summary(format!(
            "{} matching Gene Ontology terms; returning {}.",
            ids.len(),
            end - start
        ))
        .field("mode", json!("go"))
        .field("go_aspect", json!(aspect))
        .field("query", json!(query))
        .field("data_class", json!("GO"))
        .field("total", json!(ids.len()))
        .field("offset", json!(offset))
        .field("next_offset", json!((end < ids.len()).then_some(end)))
        .field("ids", json!(&ids[start..end]))
        .finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = "FB2026_03";
    const FOOTER: &str =
        r#"<strong id="release">version FB2026_03, released September 17</strong></html>"#;

    #[test]
    fn validates_vocabulary_table_release_links_count_and_order() {
        let html = format!(
            r##"{TERM_TITLE}&nbsp;2 matches &nbsp;</td>{TABLE}<tr bgcolor="#000"><th>&nbsp;CV ID&nbsp;</th><th>&nbsp;CV term&nbsp;</th></tr><tr><td>&nbsp;GO:0007219 </td><td>&nbsp;<a href="/cgi-bin/cvreport.pl?rel=is_a&id=GO%3A0007219">Notch signaling pathway</a></td></tr><tr><td>&nbsp;GO:0005634 </td><td>&nbsp;<a href="/cgi-bin/cvreport.pl?rel=is_a&id=GO%3A0005634">Nucleus</a></td></tr></table>{FOOTER}"##
        );
        assert_eq!(
            parse_ids(&html, "term", RELEASE).unwrap(),
            ["GO:0007219", "GO:0005634"]
        );
        for corrupted in [
            html.replace("GO%3A0007219", "GO%3A0005634"),
            html.replace("0005634", "0007219"),
            html.replace("2 matches", "1 match"),
            html.replace("</table>", ""),
            html.replace("</html>", ""),
            html.replace("GO:0007219", "SO:0007219"),
            html.replace("2 matches", "1 match").replace(
                "<tr><td>&nbsp;GO:0005634",
                "<tr class=\"different\"><td>&nbsp;GO:0005634",
            ),
        ] {
            assert!(parse_ids(&corrupted, "term", RELEASE).is_err());
        }
        assert!(parse_ids(&html, "term", "FB2026_04").is_err());
    }

    #[test]
    fn requires_an_explicit_empty_result_and_supports_wildcard_text() {
        let no_matches = "<h3>Your CVterms query 'missing' produced no matches</h3>";
        let empty = format!("{EMPTY_TITLE}{no_matches}{FOOTER}");
        assert!(parse_ids(&empty, "missing", RELEASE).unwrap().is_empty());
        assert!(parse_ids(&empty, "GO:0007219", RELEASE).is_err());
        let escaped = empty.replace("missing", "missing &amp; &#39;left&#39;");
        assert!(
            parse_ids(&escaped, "missing & 'left'", RELEASE)
                .unwrap()
                .is_empty()
        );
        for unsupported in [
            format!("{TERM_TITLE}{no_matches}{FOOTER}"),
            format!("{EMPTY_TITLE}{FOOTER}"),
            empty.replace("</html>", ""),
        ] {
            assert!(parse_ids(&unsupported, "missing", RELEASE).is_err());
        }
        assert_eq!(
            go_query(" mitochondri* membrane ").unwrap(),
            "mitochondri* membrane"
        );
        for value in ["", "*", "start", "0", "{name}", "value\nterm"] {
            assert!(go_query(value).is_err());
        }
    }
}
