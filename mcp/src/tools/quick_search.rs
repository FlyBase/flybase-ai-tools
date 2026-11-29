//! Search FlyBase using its ordinary, release-checked website forms.
mod curated;
mod drivers;
mod go;
mod snapshot;

use self::go::GoAspect;
use self::snapshot::{RecordClass, SpeciesCategory};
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
use serde::{Deserialize, Serialize};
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

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuickMode {
    ProteinDomain,
    Everything,
    IdSymbolName,
    References,
    Disease,
    GeneGroup,
    Pathway,
    Complex,
    Go,
    ExpressionDriver,
    CuratedExpression,
    Phenotype,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuickParams {
    /// protein_domain searches Dmel protein domains and families. everything searches full website text. id_symbol_name uses the website's ID, Symbol, Name fields. references searches publication fields. disease, gene_group, pathway, complex and go search their respective tabs. expression_driver finds driver alleles for a gene or expression pattern. curated_expression finds genes with matching expression annotations. phenotype finds Dmel alleles with matching phenotypic classes or affected anatomy.
    pub mode: QuickMode,
    /// Curated annotation fields for curated_expression, expression_driver or phenotype. Supply term names or ontology IDs. Each value is a literal term of up to 256 bytes. For curated_expression and phenotype, the characters . * [ ^ $ \ { }, ASCII percent escapes, control characters and numeric field prefixes are unsupported. When a name contains excluded punctuation, supply its ontology ID if available. For expression_driver supply a primary stage (FBdv), anatomy (FBbt) or subcellular term. Driver qualifiers and subcellular IDs use FBbt, FBdv or FBcv. Use the named qualifier fields for refinements.
    pub criteria: Option<curated::Criteria>,
    /// Search text. In expression_driver mode use a FlyBase gene ID or symbol here, or use expression criteria instead. Required for protein_domain, everything and id_symbol_name. In references mode, query searches any reference field and can be combined with other publication fields. Wildcards may accompany regular website searches. Driver mode uses exact gene symbols or complete FBgn identifiers. An empty name-based driver search is ambiguous; retry with complete IDs.
    pub query: Option<String>,
    /// Opt in to sparse pages of a large Everything or ID/Symbol/Name search (up to 350,000 classified records). Use "open" at offset 0, then pass the returned broad_snapshot with the same search and filters at any offset. After expiration, reopen the search if its membership changed.
    pub broad_snapshot: Option<String>,
    /// expression_driver only. The default alleles view returns matching allele IDs. matched_terms pages the exact ontology IDs and names matched by this search, in allele and website term order. Its total counts allele–term associations and allele_total counts all matching alleles. Gene-only searches and other matches with no attached terms contribute to allele_total and produce zero term rows. Use alleles for their IDs. Narrow a query exceeding 50,000 associations or 8 MiB of association data.
    pub driver_view: Option<drivers::DriverView>,
    /// GO only. Search all branches by default, or select molecular_function, biological_process, or cellular_component.
    pub go_aspect: Option<GoAspect>,
    /// Website Data Class selector for everything/id_symbol_name. FBtp includes FBmc and FBms, as in the website Data Class tab.
    pub record_class: Option<RecordClass>,
    /// Class facet filters over the resulting hit list, independent of record_class. Omit or pass [] to include all matching classes. Available for text, reference, disease, gene group, pathway and complex results.
    #[schemars(length(max = 35))]
    pub result_classes: Option<Vec<RecordClass>>,
    /// Website species categories. Omit for the website default selection, pass [] for every category, or list specific categories. Available for text, reference, disease, gene group, pathway and complex results.
    #[schemars(length(max = 15))]
    pub species_categories: Option<Vec<SpeciesCategory>>,
    /// References only. Author text accepts website Boolean operators, e.g. Nusslein-Volhard NOT Wieschaus.
    pub author: Option<String>,
    /// References only. Publication year, range, inclusive < or > bound, or exclusion using NOT or !.
    pub year: Option<String>,
    /// References only. Text to search in the publication title or abstract.
    pub r#abstract: Option<String>,
    /// References only. Publication journal name or abbreviation.
    pub journal: Option<String>,
    /// References only. Publication type, e.g. paper or review.
    pub r#type: Option<String>,
    /// References only. FlyBase FBrf ID, PMID, PMCID or DOI.
    pub reference_id: Option<String>,
    /// Hits per page (default 25, maximum 100).
    pub limit: Option<u32>,
    /// Number of IDs to skip. Continue using next_offset.
    pub offset: Option<u32>,
}

impl QuickParams {
    fn has_reference_fields(&self) -> bool {
        self.author.is_some()
            || self.year.is_some()
            || self.r#abstract.is_some()
            || self.journal.is_some()
            || self.r#type.is_some()
            || self.reference_id.is_some()
    }
}

fn unavailable(msg: &str) -> ToolError {
    website::unavailable(TOOL, msg)
}

fn invalid(arg: &'static str, message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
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
    website::check_content_type(TOOL, &response, "text/html")?;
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
        description = "Search using FlyBase website QuickSearch. Select everything for full text, id_symbol_name for IDs, symbols and names, references for publication fields, or protein_domain for D. melanogaster genes by InterPro domain ID, signature name or UniProt protein family. Select disease for disease terms, models and associated genes or alleles. Select gene_group, pathway or complex for the respective annotation types. Select go to find Gene Ontology terms by name, synonym, accession and optional aspect. Search a website data class with record_class in the general text modes. Paged IDs are returned in website order. Website HitList results include counts and support class and species filters. Use curated_expression or phenotype for coordinated annotation criteria and expression_driver for driver alleles matching a gene or expression pattern."
    )]
    pub async fn quick_search(
        &self,
        Parameters(p): Parameters<QuickParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let result = async {
            snapshot::validate_broad_request(&p)?;
            if p.driver_view.is_some() && p.mode != QuickMode::ExpressionDriver {
                return Err(invalid(
                    "driver_view",
                    "use expression_driver mode for a driver result view",
                ));
            }
            if p.go_aspect.is_some() && p.mode != QuickMode::Go {
                return Err(invalid("go_aspect", "use go mode to select a GO aspect"));
            }
            if p.mode == QuickMode::ExpressionDriver {
                return drivers::search(self, &p).await;
            }
            if matches!(p.mode, QuickMode::CuratedExpression | QuickMode::Phenotype) {
                return curated::search(self, &p).await;
            }
            if p.criteria.is_some() {
                return Err(invalid(
                    "criteria",
                    "criteria applies to expression_driver, curated_expression and phenotype modes",
                ));
            }
            if p.mode == QuickMode::Go {
                return go::search(self, &p).await;
            }
            if p.mode != QuickMode::ProteinDomain {
                return snapshot::search(self, &p).await;
            }
            if p.record_class.is_some()
                || p.result_classes.is_some()
                || p.species_categories.is_some()
                || p.has_reference_fields()
            {
                return Err(invalid(
                    "mode",
                    "protein_domain searches Dmel genes with no additional filters",
                ));
            }
            let query = query_text(p.query.as_deref().unwrap_or_default())?;
            let ids = DOMAINS
                .try_get_with((self.release.clone(), query.to_owned()), async {
                    let _permit = self.limits.website(TOOL).await?;
                    load_domains(query, &self.release).await
                })
                .await
                .map_err(|e| (*e).clone())?;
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
