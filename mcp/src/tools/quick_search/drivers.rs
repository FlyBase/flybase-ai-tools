//! Release-checked lookup behind the FlyBase GAL4 expression-driver form.
use super::{QuickParams, TOOL, curated::Criteria, invalid, unavailable};
use crate::{
    backends::website,
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::Envelope,
    server::FlyBaseServer,
};
use moka::future::Cache;
use reqwest::Url;
use rmcp::model::CallToolResult;
use serde::Deserialize;
use serde_json::json;
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

const ENDPOINT: website::SearchEndpoint = website::SearchEndpoint::ExpressionDrivers;
const MAX_BYTES: usize = 8 * 1024 * 1024;
type Ids = Arc<Vec<String>>;
static RESULTS: LazyLock<Cache<(String, String), Ids>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(12 * 1024 * 1024)
        .weigher(|key: &(String, String), ids: &Ids| (512 + key.1.len() + ids.len() * 48) as u32)
        .time_to_live(Duration::from_secs(120))
        .build()
});

#[derive(Deserialize)]
struct Response {
    resultset: ResultSet,
}
#[derive(Deserialize)]
struct ResultSet {
    api_version: String,
    data_provider: String,
    data_version: String,
    query_url: String,
    result: Vec<Record>,
}
#[derive(Deserialize)]
struct Record {
    id: String,
}

fn term<'a>(arg: &'static str, raw: &'a str) -> ToolResult<&'a str> {
    let value = raw.trim();
    if value.is_empty() || value == "0" || raw.len() > 256 || raw.chars().any(char::is_control) {
        return Err(invalid(
            arg,
            "supply a gene symbol, identifier or expression term of up to 256 bytes",
        ));
    }
    Ok(value)
}

fn pattern_term<'a>(field: &str, value: &'a str) -> ToolResult<&'a str> {
    let value = term("criteria", value)?;
    // The driver form accepts different ontology identifiers from curated-expression search.
    if let Some((ns, id)) = value.split_once(':')
        && (matches!(ns, "FBbt" | "FBdv" | "FBcv" | "GO" | "DO" | "DOID")
            || ns.bytes().all(|c| c.is_ascii_alphabetic())
                && !id.is_empty()
                && id.bytes().all(|c| c.is_ascii_digit()))
    {
        if !matches!((ns, id.len()), ("FBbt" | "FBdv", 8) | ("FBcv", 7))
            || !id.bytes().all(|c| c.is_ascii_digit())
        {
            return Err(invalid(
                "criteria",
                "supply a complete FBbt or FBdv ID with eight digits, a complete FBcv ID with seven digits, or an exact term name",
            ));
        }
        let supported = match field {
            "stage" => ns == "FBdv",
            "anatomy" => ns == "FBbt",
            _ => matches!(ns, "FBbt" | "FBdv" | "FBcv"),
        };
        if !supported {
            return Err(invalid(
                "criteria",
                "unsupported driver ontology ID for this field: stage takes FBdv, anatomy FBbt, qualifiers and subcellular terms take FBbt, FBdv or FBcv",
            ));
        }
    } else if ["FBbt", "FBdv", "FBcv", "GO", "DO", "DOID"]
        .iter()
        .any(|ns| {
            value.strip_prefix(ns).is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
            })
        })
    {
        return Err(invalid(
            "criteria",
            "include the colon in the complete ontology ID",
        ));
    }
    Ok(value)
}

fn request(p: &QuickParams) -> ToolResult<Url> {
    if p.record_class.is_some()
        || p.result_classes.is_some()
        || p.species_categories.is_some()
        || p.has_reference_fields()
    {
        return Err(invalid(
            "mode",
            "expression_driver takes a gene query or expression criteria, plus offset and limit",
        ));
    }
    let mut url = Url::parse(ENDPOINT.url()).expect("fixed FlyBase API URL");
    match (&p.query, &p.criteria) {
        (Some(q), None) => {
            let q = term("query", q)?;
            if !q.chars().any(|c| c.is_alphanumeric() || c == '_') {
                return Err(invalid(
                    "query",
                    "supply a gene identifier or symbol containing a letter, digit or underscore",
                ));
            }
            let accession = q.starts_with("FB")
                && q.as_bytes()
                    .get(2..4)
                    .is_some_and(|v| v.iter().all(u8::is_ascii_alphabetic))
                && q.get(4..)
                    .is_some_and(|v| v.bytes().all(|b| b.is_ascii_digit()));
            if q.contains(['*', '?']) || accession && !(q.starts_with("FBgn") && q.len() == 11) {
                return Err(invalid(
                    "query",
                    "supply an exact gene symbol or a complete FBgn identifier",
                ));
            }
            url.query_pairs_mut().append_pair("gene", q);
        }
        (None, Some(Criteria::Expression(e))) => {
            let mut params = url.query_pairs_mut();
            let mut primary = false;
            for (name, raw) in e.driver_inputs() {
                if let Some(raw) = raw {
                    params.append_pair(name, pattern_term(name, raw)?);
                    primary |= matches!(name, "stage" | "anatomy" | "subcellular");
                }
            }
            if !primary {
                return Err(invalid(
                    "criteria",
                    "supply a developmental stage, anatomy or subcellular term, optionally with qualifiers",
                ));
            }
        }
        _ => {
            return Err(invalid(
                "query",
                "use exactly one gene query or one set of expression criteria",
            ));
        }
    }
    Ok(url)
}

fn membership(body: &str, url: &Url, release: &str) -> ToolResult<Vec<String>> {
    let bad = || unavailable("could not verify the expression-driver result");
    let set = serde_json::from_str::<Response>(body)
        .map_err(|_| bad())?
        .resultset;
    if set.api_version != "1.0"
        || set.data_provider != "FlyBase"
        || set.data_version != release
        || set.query_url != url.as_str()
    {
        return Err(bad());
    }
    if set.result.len() > 100_000 {
        return Err(ToolError::LimitExceeded {
            tool: TOOL,
            message: "more than 100,000 expression-driver matches; narrow the query".into(),
        });
    }
    let mut ids = Vec::with_capacity(set.result.len());
    for item in set.result {
        if !item
            .id
            .strip_prefix("FBal")
            .is_some_and(|s| s.len() == 7 && s.bytes().all(|b| b.is_ascii_digit()))
            || ids.last().is_some_and(|prior: &String| prior >= &item.id)
        {
            return Err(bad());
        }
        ids.push(item.id);
    }
    Ok(ids)
}

// The native form returns the same empty list for unresolved inputs and true zero-hit queries.
async fn confirm_empty_inputs(server: &FlyBaseServer, url: &Url) -> ToolResult<()> {
    let unresolved = || {
        invalid(
            "query or criteria",
            "the FlyBase driver search returned no records and could not confirm the input; retry with a current gene or ontology ID",
        )
    };
    for (field, value) in url.query_pairs() {
        let current = if field == "gene" {
            if !value.starts_with("FBgn") || !crate::tools::resolve::looks_like_fb_id(&value) {
                return Err(unresolved());
            }
            let found =
                crate::tools::resolve::resolve_ids(&server.chado, TOOL, &[value.into_owned()])
                    .await?;
            found.first().is_some_and(|row| row.status == "current")
        } else {
            let (db, accession) =
                crate::report::cvterm::parse_term_id(&value).ok_or_else(unresolved)?;
            server
                .chado
                .query(TOOL, "report/cvterm/term", &[&db, &accession])
                .await?
                .iter()
                .any(|row| !row.get::<_, bool>("is_obsolete"))
        };
        if !current {
            return Err(unresolved());
        }
    }
    Ok(())
}

pub(super) async fn search(server: &FlyBaseServer, p: &QuickParams) -> ToolResult<CallToolResult> {
    let url = request(p)?;
    let ids = RESULTS
        .try_get_with((server.release.clone(), url.to_string()), async {
            let _permit = server.limits.website(TOOL).await?;
            let response = ENDPOINT
                .request(TOOL, url.query())?
                .send()
                .await
                .map_err(|_| unavailable("expression-driver lookup unavailable"))?;
            website::check_content_type(TOOL, &response, "application/json")?;
            Ok::<_, ToolError>(Arc::new(membership(
                &website::body(TOOL, response, MAX_BYTES).await?,
                &url,
                &server.release,
            )?))
        })
        .await
        .map_err(|e| (*e).clone())?;
    if ids.is_empty() {
        confirm_empty_inputs(server, &url).await?;
    }
    let offset = p.offset.unwrap_or(0) as usize;
    let start = offset.min(ids.len());
    let end = (start + clamp_limit(p.limit) as usize).min(ids.len());
    Ok(Envelope::new(TOOL, &server.release)
        .summary(format!(
            "{} matching expression-driver alleles; returning {}.",
            ids.len(),
            end - start
        ))
        .field("mode", json!(p.mode))
        .field("data_class", json!("allele"))
        .field("total", json!(ids.len()))
        .field("offset", json!(offset))
        .field("next_offset", json!((end < ids.len()).then_some(end)))
        .field("ids", json!(&ids[start..end]))
        .finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separates_gene_and_pattern_forms() {
        for input in [
            json!({"mode":"expression_driver"}),
            json!({"mode":"expression_driver","query":"?"}),
            json!({"mode":"expression_driver","query":"FBal0000001"}),
            json!({"mode":"expression_driver","query":"elav*"}),
            json!({"mode":"expression_driver","criteria":{"anatomy":"FBbt:0"}}),
            json!({"mode":"expression_driver","criteria":{"stage":"FBdv00005289"}}),
            json!({"mode":"expression_driver","criteria":{"anatomy_qualifier":"dorsal"}}),
            json!({"mode":"expression_driver","criteria":{"cellular_component":"GO:0005575"}}),
            json!({"mode":"expression_driver", "query":"elav", "criteria":{"anatomy":"wing disc"}}),
            json!({"mode":"expression_driver", "criteria":{"phenotype_class":"lethal"}}),
            json!({"mode":"expression_driver", "criteria":{"anatomy":"0"}}),
            json!({"mode":"expression_driver", "query":"elav", "species_categories":[]}),
        ] {
            assert!(request(&serde_json::from_value(input).unwrap()).is_err());
        }
        assert_eq!(
            pattern_term("anatomy", "example: anatomical region").unwrap(),
            "example: anatomical region"
        );
        assert!(pattern_term("stage", "FBdv: not an identifier").is_err());
        assert!(pattern_term("anatomy", "SO:0000001").is_err());
        let p = serde_json::from_value(json!({"mode":"expression_driver", "criteria":{"anatomy":"wing disc","anatomy_qualifier":"dorsal"}})).unwrap();
        assert_eq!(
            request(&p).unwrap().as_str(),
            format!("{}?anatomy=wing+disc&anatomyq=dorsal", ENDPOINT.url())
        );
    }
    #[test]
    fn accepts_only_verified_ordered_driver_ids() {
        let url = Url::parse(&format!("{}?gene=elav", ENDPOINT.url())).unwrap();
        let reply = json!({"resultset":{"api_version":"1.0","data_provider":"FlyBase","data_version":"FB2026_03","query_url":url.as_str(),"result":[{"id":"FBal0000001"},{"id":"FBal0000002"}]}});
        let raw = reply.to_string();
        assert_eq!(membership(&raw, &url, "FB2026_03").unwrap().len(), 2);
        for wrong in [
            raw.replace("FBal0000002", "FBal0000001"),
            raw.replace("FB2026_03", "FB2026_04"),
            raw.replace("gene=elav", "gene=wg"),
            raw.replace("FBal0000001", "FBgn0000001"),
        ] {
            assert!(membership(&wrong, &url, "FB2026_03").is_err());
        }
    }
}
