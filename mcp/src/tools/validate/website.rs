//! Release-checked ID Validator report from the FlyBase website.
mod report;

use super::ValidateParams;
use crate::{
    backends::website,
    error::{ToolError, ToolResult},
    limits::MAX_JSON_BYTES,
    output::Envelope,
    server::FlyBaseServer,
};
use report::Report;
use reqwest::multipart::Form;
use rmcp::model::CallToolResult;
use serde_json::json;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

const TOOL: &str = "validate_ids";
const MAX_INPUTS: usize = 1_000;
const MAX_TOKEN_BYTES: usize = 200;
const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;
const MAX_PAGE_BYTES: usize = MAX_JSON_BYTES - 4096;
const SOURCE_FORM: &str = "https://flybase.org/convert/id";
const SOURCE_ACTION: &str = "https://flybase.org/cgi-bin/export2batch.pl";

#[derive(Hash, PartialEq, Eq)]
struct Query {
    release: String,
    ids: Vec<String>,
    synonyms: bool,
    non_dmel: bool,
}

static REPORTS: LazyLock<moka::future::Cache<Arc<Query>, Arc<Report>>> = LazyLock::new(|| {
    moka::future::Cache::builder()
        .max_capacity(32 * 1024 * 1024)
        .weigher(|query: &Arc<Query>, report: &Arc<Report>| {
            (query.release.capacity()
                + query.ids.capacity() * size_of::<String>()
                + query.ids.iter().map(String::capacity).sum::<usize>()
                + report.byte_weight()
                + 512) as u32
        })
        .time_to_live(Duration::from_secs(120))
        .build()
});

fn invalid(arg: &'static str, message: impl Into<String>) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
}

impl Query {
    fn new(release: String, p: ValidateParams) -> ToolResult<Self> {
        if p.target_class.is_some() || p.species.is_some() {
            return Err(invalid(
                "target_class/species",
                "in website mode use include_non_dmel to change the species selection",
            ));
        }
        if p.ids.is_empty() {
            return Err(invalid("ids", "provide at least one identifier"));
        }
        if p.ids.len() > MAX_INPUTS {
            return Err(ToolError::LimitExceeded {
                tool: TOOL,
                message: format!("website mode accepts up to {MAX_INPUTS} inputs; split the list"),
            });
        }
        static WORD: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\w").unwrap());
        let mut ids = p.ids;
        for (index, id) in ids.iter_mut().enumerate() {
            let clean = id.trim();
            // The browser validates tokens from the pasted text. Percent decoding in the
            // website can also change '+' and introduce separators; reject that encoding.
            if clean.len() > MAX_TOKEN_BYTES
                || clean.contains(|c: char| c.is_whitespace() || c.is_control() || c == '%')
                || !WORD.is_match(clean)
            {
                return Err(invalid(
                    "ids",
                    format!(
                        "item {} must be one ID or symbol token of up to {MAX_TOKEN_BYTES} UTF-8 bytes without a percent sign",
                        index + 1
                    ),
                ));
            }
            if clean.len() != id.len() {
                *id = clean.to_owned();
            }
        }
        Ok(Self {
            release,
            ids,
            synonyms: p.include_synonyms.unwrap_or(true),
            non_dmel: p.include_non_dmel.unwrap_or(false),
        })
    }

    fn multipart_form(&self) -> Form {
        // Match the browser's UTF-8 multipart text form. The urlencoded endpoint
        // follows the legacy byte-oriented rules and can give different results.
        let mut form = Form::new()
            .text("mode", "validate")
            .text("caller", "IDC")
            .text("ids", self.ids.join("\n"));
        if self.synonyms {
            form = form.text("synonyms", "on");
        }
        if self.non_dmel {
            form = form.text("nondmel", "on");
        }
        form
    }
}

async fn fetch(server: &FlyBaseServer, query: &Query) -> ToolResult<Arc<Report>> {
    let _permit = server.limits.website(TOOL).await?;
    let client = website::client(TOOL)?;
    metrics::counter!("flybase_mcp_id_validator_website_requests_total").increment(1);
    let response = client
        .post(SOURCE_ACTION)
        .multipart(query.multipart_form())
        .send()
        .await
        .map_err(|_| website::unavailable(TOOL, "could not reach the FlyBase ID Validator"))?;
    if response.status() == reqwest::StatusCode::PAYLOAD_TOO_LARGE {
        return Err(ToolError::LimitExceeded {
            tool: TOOL,
            message: "the FlyBase ID Validator could not render this report; split the list".into(),
        });
    }
    website::check_content_type(TOOL, &response, "text/html")?;
    let doc = website::body(TOOL, response, MAX_HTML_BYTES).await?;
    Report::parse(&doc, query).map(Arc::new)
}

pub(super) async fn validate(
    server: &FlyBaseServer,
    mut p: ValidateParams,
) -> ToolResult<CallToolResult> {
    let offset = p.offset.unwrap_or(0);
    let limit = p.limit.unwrap_or(100);
    let report_id = match (offset, p.report_id.take()) {
        (0, None) => None,
        (0, Some(_)) => {
            return Err(invalid(
                "report_id",
                "omit report_id when starting at offset 0",
            ));
        }
        (_, Some(id))
            if id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            Some(
                u128::from_str_radix(&id, 16)
                    .map_err(|_| invalid("report_id", "invalid report ID"))?,
            )
        }
        (_, _) => {
            return Err(invalid(
                "report_id",
                "copy the report_id from the first page",
            ));
        }
    };
    let query = Arc::new(Query::new(server.release.clone(), p)?);
    if offset > query.ids.len() {
        return Err(invalid(
            "offset",
            "cannot exceed the number of submitted inputs",
        ));
    }
    if !(1..=MAX_INPUTS).contains(&limit) {
        return Err(invalid(
            "limit",
            format!("must be between 1 and {MAX_INPUTS}"),
        ));
    }
    let report = if offset == 0 {
        REPORTS
            .try_get_with(query.clone(), fetch(server, &query))
            .await
            .map_err(|error| (*error).clone())?
    } else {
        REPORTS.get(&query).await.filter(|report| Some(report.id) == report_id).ok_or_else(|| {
            invalid(
                "report_id",
                "no active website report for this report_id and these inputs; restart at offset 0",
            )
        })?
    };
    let mut bytes = 0;
    let mut items = Vec::new();
    for row in report.rows.iter().skip(offset).take(limit) {
        let item = json!(row);
        let size = item.to_string().len() + 1;
        if size > MAX_PAGE_BYTES - bytes {
            if items.is_empty() {
                return Err(ToolError::LimitExceeded {
                    tool: TOOL,
                    message: format!(
                        "input at offset {offset} has too many matches; narrow the website options"
                    ),
                });
            }
            break;
        }
        bytes += size;
        items.push(item);
    }
    let next_offset = offset + items.len();
    let has_more = next_offset < report.rows.len();
    Ok(Envelope::new(TOOL, &server.release)
        .summary(format!(
            "FlyBase ID Validator returned {} of {} submitted items.",
            items.len(),
            report.rows.len()
        ))
        .link("id_validator", SOURCE_FORM.into())
        .field("mode", json!("website"))
        .field("report_id", json!(format!("{:032x}", report.id)))
        .field("include_synonyms", json!(query.synonyms))
        .field("include_non_dmel", json!(query.non_dmel))
        .field("results", json!(items))
        .field("total", json!(report.rows.len()))
        .field(
            "unique_validated_count",
            json!(report.unique_validated_count),
        )
        .field("unknown_count", json!(report.unknown_count))
        .field("offset", json!(offset))
        .field("returned_count", json!(next_offset - offset))
        .field("has_more", json!(has_more))
        .field("next_offset", json!(has_more.then_some(next_offset)))
        .finish())
}
