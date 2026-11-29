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
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

const ENDPOINT: website::SearchEndpoint = website::SearchEndpoint::ExpressionDrivers;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_ASSOCIATIONS: usize = 50_000;
const MAX_TERM_RESULT_BYTES: usize = 8 * 1024 * 1024;
type Ids = Arc<Vec<String>>;
static RESULTS: LazyLock<Cache<(String, String), Ids>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(12 * 1024 * 1024)
        .weigher(|key: &(String, String), ids: &Ids| (512 + key.1.len() + ids.len() * 48) as u32)
        .time_to_live(Duration::from_secs(120))
        .build()
});

#[derive(Deserialize)]
struct Response<T> {
    resultset: ResultSet<T>,
}
#[derive(Deserialize)]
struct ResultSet<T> {
    api_version: String,
    data_provider: String,
    data_version: String,
    query_url: String,
    result: Vec<T>,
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

#[derive(Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DriverView {
    Alleles,
    MatchedTerms,
}

#[derive(Deserialize)]
struct Term {
    id: String,
    name: String,
}
#[derive(Deserialize)]
struct AnnotatedAllele {
    id: String,
    expression_terms: Vec<Term>,
}
#[derive(Serialize)]
struct Association {
    allele_id: String,
    term_id: String,
    term_name: String,
}
struct TermResult {
    allele_total: usize,
    rows: Vec<Association>,
    bytes: u32,
}
type TermCacheKey = (String, String);
static TERMS: LazyLock<Cache<TermCacheKey, Arc<TermResult>>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(12 * 1024 * 1024)
        .weigher(|key: &TermCacheKey, r: &Arc<TermResult>| {
            r.bytes
                .saturating_add((512 + key.0.len() + key.1.len()) as u32)
        })
        .time_to_live(Duration::from_secs(120))
        .build()
});

fn verified_rows<T: DeserializeOwned>(
    body: &str,
    url: &Url,
    release: &str,
    id: impl Fn(&T) -> &str,
) -> ToolResult<Vec<T>> {
    let bad = || unavailable("could not verify the expression-driver result");
    let set = serde_json::from_str::<Response<T>>(body)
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
    let mut last = None;
    for row in &set.result {
        let allele = id(row);
        if !allele
            .strip_prefix("FBal")
            .is_some_and(|s| s.len() == 7 && s.bytes().all(|b| b.is_ascii_digit()))
            || last.is_some_and(|prior| prior >= allele)
        {
            return Err(bad());
        }
        last = Some(allele);
    }
    Ok(set.result)
}

fn membership(body: &str, url: &Url, release: &str) -> ToolResult<Vec<String>> {
    Ok(
        verified_rows(body, url, release, |r: &Record| r.id.as_str())?
            .into_iter()
            .map(|r| r.id)
            .collect(),
    )
}

fn matched_terms(body: &str, url: &Url, release: &str) -> ToolResult<TermResult> {
    let alleles = verified_rows(body, url, release, |r: &AnnotatedAllele| r.id.as_str())?;
    let allele_total = alleles.len();
    let count: usize = alleles.iter().map(|a| a.expression_terms.len()).sum();
    let too_large = || ToolError::LimitExceeded {
        tool: TOOL,
        message:
            "matched term view exceeds 50,000 associations or 8 MiB; narrow the expression query"
                .into(),
    };
    if count > MAX_ASSOCIATIONS {
        return Err(too_large());
    }
    let mut rows = Vec::with_capacity(count);
    let mut bytes = rows.capacity() * std::mem::size_of::<Association>();
    for allele in alleles {
        for t in allele.expression_terms {
            if t.id.len() > 64
                || crate::report::cvterm::parse_term_id(&t.id).is_none()
                || t.name.trim().is_empty()
                || t.name.len() > 512
                || t.name.chars().any(char::is_control)
            {
                return Err(unavailable("could not verify a matched expression term"));
            }
            let allele_id = allele.id.clone();
            bytes += allele_id.capacity() + t.id.capacity() + t.name.capacity();
            if bytes > MAX_TERM_RESULT_BYTES {
                return Err(too_large());
            }
            rows.push(Association {
                allele_id,
                term_id: t.id,
                term_name: t.name,
            });
        }
    }
    Ok(TermResult {
        allele_total,
        rows,
        bytes: bytes.try_into().unwrap_or(u32::MAX),
    })
}

async fn fetch(server: &FlyBaseServer, url: &Url) -> ToolResult<String> {
    let _permit = server.limits.website(TOOL).await?;
    let response = ENDPOINT
        .request(TOOL, url.query())?
        .send()
        .await
        .map_err(|_| unavailable("expression-driver lookup unavailable"))?;
    website::check_content_type(TOOL, &response, "application/json")?;
    website::body(TOOL, response, MAX_BYTES).await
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
    if p.driver_view == Some(DriverView::MatchedTerms) {
        let data = TERMS
            .try_get_with((server.release.clone(), url.to_string()), async {
                let body = fetch(server, &url).await?;
                matched_terms(&body, &url, &server.release).map(Arc::new)
            })
            .await
            .map_err(|e| (*e).clone())?;
        if data.allele_total == 0 {
            confirm_empty_inputs(server, &url).await?
        }
        let offset = p.offset.unwrap_or(0) as usize;
        let start = offset.min(data.rows.len());
        let end = (start + clamp_limit(p.limit) as usize).min(data.rows.len());
        return Ok(Envelope::new(TOOL, &server.release)
            .summary(format!(
                "{} matching allele-term associations across {} matching alleles; returning {}.",
                data.rows.len(),
                data.allele_total,
                end - start
            ))
            .field("mode", json!(p.mode))
            .field("driver_view", json!("matched_terms"))
            .field("allele_total", json!(data.allele_total))
            .field("total", json!(data.rows.len()))
            .field("offset", json!(offset))
            .field("next_offset", json!((end < data.rows.len()).then_some(end)))
            .field("rows", json!(&data.rows[start..end]))
            .finish());
    }
    let ids = RESULTS
        .try_get_with((server.release.clone(), url.to_string()), async {
            let body = fetch(server, &url).await?;
            membership(&body, &url, &server.release).map(Arc::new)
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
    #[tokio::test]
    async fn maximum_association_count_remains_cacheable_across_pages() {
        let url = Url::parse(&format!("{}?anatomy=test", ENDPOINT.url())).unwrap();
        let term = json!({"id":"FBbt:00001778","name":"wing disc"});
        let source = |count, name: &str| {
            json!({"resultset":{"api_version":"1.0","data_provider":"FlyBase","data_version":"FB2026_03","query_url":url.as_str(),"result":[{"id":"FBal0000001","expression_terms":vec![json!({"name":name,"id":term["id"]});count]}]}}).to_string()
        };
        let at_limit =
            matched_terms(&source(MAX_ASSOCIATIONS, "wing disc"), &url, "FB2026_03").unwrap();
        assert_eq!(at_limit.rows.len(), MAX_ASSOCIATIONS);
        let key = ("FB2026_03".to_owned(), url.to_string());
        TERMS.insert(key.clone(), Arc::new(at_limit)).await;
        TERMS.run_pending_tasks().await;
        for offset in [0, 100] {
            let cached = TERMS.get(&key).await.unwrap();
            assert_eq!(cached.rows[offset..offset + 100].len(), 100);
        }
        assert!(matches!(
            matched_terms(
                &source(MAX_ASSOCIATIONS + 1, "wing disc"),
                &url,
                "FB2026_03"
            ),
            Err(ToolError::LimitExceeded { .. })
        ));
        assert!(matches!(
            matched_terms(&source(32_000, &"x".repeat(200)), &url, "FB2026_03"),
            Err(ToolError::LimitExceeded { .. })
        ));
    }

    #[test]
    fn matching_term_rows_preserve_query_order_and_gene_only_alleles() {
        let url = Url::parse(&format!("{}?anatomy=test", ENDPOINT.url())).unwrap();
        let result = json!({"resultset":{"api_version":"1.0","data_provider":"FlyBase","data_version":"FB2026_03","query_url":url.as_str(),"result":[
            {"id":"FBal0000001","expression_terms":[]},{"id":"FBal0000002","expression_terms":[{"id":"FBbt:00001778","name":"wing disc"},{"id":"FBcv:0000059","name":"dorsal"}]}]}});
        let text = result.to_string();
        let verified = matched_terms(&text, &url, "FB2026_03").unwrap();
        assert_eq!(verified.allele_total, 2);
        assert_eq!(verified.rows.len(), 2);
        assert_eq!(verified.rows[0].term_name, "wing disc");
        assert_eq!(verified.rows[1].term_id, "FBcv:0000059");
        assert_eq!(verified.rows[1].allele_id, "FBal0000002");
        for bad in [
            text.replace("FBcv:0000059", "unknown"),
            text.replace("dorsal", ""),
            text.replace("FBal0000002", "FBal0000001"),
        ] {
            assert!(matched_terms(&bad, &url, "FB2026_03").is_err());
        }
        assert_eq!(
            membership(&text.replace("dorsal", ""), &url, "FB2026_03")
                .unwrap()
                .len(),
            2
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
