//! Paged, release-checked QuickSearch results from FlyBase's website.
use super::{QuickMode, QuickParams, TOOL, invalid, unavailable};
use crate::{
    backends::website,
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::Envelope,
    server::FlyBaseServer,
};
use moka::future::Cache;
use regex::Regex;
use reqwest::{Response, StatusCode};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::sync::{Mutex, Semaphore};

const SEARCH: &str = "https://flybase.org/search/";
const REFERENCES: &str = "https://flybase.org/search/references";
const DISEASE: &str = "https://flybase.org/search/disease/";
const GENE_GROUP: &str = "https://flybase.org/search/FBgg/gene_group";
const PATHWAY: &str = "https://flybase.org/search/FBgg/pathway";
const COMPLEX: &str = "https://flybase.org/search/FBgg/complex";
const PAGE: &str = "https://flybase.org/api/hitlist/page/";
const MAX_SEARCH_HTML: usize = 2 * 1024 * 1024;
const MAX_PAGE_JSON: usize = 8 * 1024 * 1024;
const MAX_MATCHES: usize = 50_000;
const MAX_BROAD_MATCHES: usize = 350_000;
// A native page calculates facets across its whole result set. Reserve at most
// one website request for the opt-in broad lane at any time.
static BROAD_REQUEST: Semaphore = Semaphore::const_new(1);
const REQUEST_BUDGET: Duration = Duration::from_secs(40);
static YEAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:(?:not\s+|!\s*)?(?:[0-9]{4}(?:(?:--|-|\.\.)[0-9]{4})?|[<>]\s*[0-9]{4}))$")
        .expect("valid year pattern")
});

macro_rules! record_classes {
    ($($variant:ident => $value:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord)]
        pub enum RecordClass {
            $(#[serde(rename = $value)] $variant),+
        }

        impl RecordClass {
            fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $value),+
                }
            }

            fn from_wire(value: &str) -> Option<Self> {
                match value {
                    $($value => Some(Self::$variant)),+,
                    _ => None,
                }
            }
        }
    };
}

record_classes! {
    Chebi => "CHEBI",
    Doid => "DOID",
    Aberration => "FBab",
    Allele => "FBal",
    Balancer => "FBba",
    ImagingMethod => "FBbi",
    Anatomy => "FBbt",
    Chemical => "FBch",
    Clone => "FBcl",
    SplitSystemCombination => "FBco",
    FlyBaseOntology => "FBcv",
    Development => "FBdv",
    GeneGroup => "FBgg",
    Gene => "FBgn",
    DiseaseModel => "FBhh",
    Interaction => "FBig",
    Image => "FBim",
    Dataset => "FBlc",
    MolecularConstruct => "FBmc",
    MolecularSegment => "FBms",
    Polypeptide => "FBpp",
    Reference => "FBrf",
    SequenceFeature => "FBsf",
    Strain => "FBsn",
    Stock => "FBst",
    StockOntology => "FBsv",
    CellLine => "FBtc",
    NaturalTransposon => "FBte",
    Insertion => "FBti",
    ExperimentalTool => "FBto",
    TransgenicConstruct => "FBtp",
    Transcript => "FBtr",
    GeneOntology => "GO",
    MolecularInteractionOntology => "MI",
    SequenceOntology => "SO",
}

impl RecordClass {
    fn of_id(id: &str) -> Option<Self> {
        let split = id.find(|c: char| c == ':' || c.is_ascii_digit())?;
        let (prefix, accession) = id.split_at(split);
        let class = Self::from_wire(prefix)?;
        let accession = match class {
            Self::Chebi
            | Self::Doid
            | Self::ImagingMethod
            | Self::Anatomy
            | Self::FlyBaseOntology
            | Self::Development
            | Self::StockOntology
            | Self::GeneOntology
            | Self::MolecularInteractionOntology
            | Self::SequenceOntology => accession.strip_prefix(':')?,
            _ => accession,
        };
        (!accession.is_empty() && accession.bytes().all(|b| b.is_ascii_digit())).then_some(class)
    }

    fn includes(self, record: Self) -> bool {
        self == record
            || (self == Self::TransgenicConstruct
                && matches!(record, Self::MolecularConstruct | Self::MolecularSegment))
    }
}

#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum SpeciesCategory {
    Dmel,
    Dsim,
    Dsec,
    Dyak,
    Dere,
    Dana,
    Dpse,
    Dper,
    Dwil,
    Dmoj,
    Dvir,
    Dgri,
    OtherDros,
    Hsap,
    Other,
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct SearchForm {
    broad: bool,
    url: String,
    fields: Vec<(&'static str, String)>,
}

#[derive(Clone, Deserialize)]
struct Snapshot {
    #[serde(rename = "search_snapshot")]
    token: String,
    release: String,
    total: usize,
    filters: InitialFilters,
}

#[derive(Clone, Deserialize)]
struct InitialFilters {
    species: InitialSpecies,
}

#[derive(Clone, Deserialize)]
struct InitialSpecies {
    selected: Vec<SpeciesCategory>,
}

type SharedSnapshot = Arc<Mutex<Snapshot>>;
type SnapshotKey = (String, SearchForm);
static SNAPSHOTS: LazyLock<Cache<SnapshotKey, SharedSnapshot>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(64)
        .time_to_live(Duration::from_secs(300))
        .build()
});

#[derive(Serialize)]
struct PageRequest<'a> {
    token: &'a str,
    offset: usize,
    limit: usize,
    filters: PageFilters<'a>,
}

#[derive(Serialize)]
struct PageFilters<'a> {
    classes: &'a [RecordClass],
    species: &'a [SpeciesCategory],
}

#[derive(Clone, Copy)]
struct PageOptions<'a> {
    broad_snapshot: Option<&'a str>,
    classes: &'a [RecordClass],
    species: Option<&'a [SpeciesCategory]>,
    offset: usize,
    limit: usize,
    record_class: Option<RecordClass>,
}

#[derive(Deserialize)]
struct PageResponse {
    release: String,
    page: Page,
}

#[derive(Deserialize)]
struct Page {
    total: usize,
    filtered: usize,
    classes: BTreeMap<RecordClass, usize>,
    species: BTreeMap<SpeciesCategory, usize>,
    ids: Vec<String>,
    categories: BTreeMap<String, SpeciesCategory>,
}

fn text<'a>(arg: &'static str, raw: &'a str) -> ToolResult<&'a str> {
    let trimmed = raw.trim();
    if raw.chars().any(char::is_control)
        || trimmed.len() > 512
        || !trimmed.chars().any(char::is_alphanumeric)
    {
        return Err(invalid(
            arg,
            "enter text containing letters or numbers, up to 512 UTF-8 bytes without control characters",
        ));
    }
    Ok(trimmed)
}

impl SearchForm {
    fn from_params(p: &QuickParams) -> ToolResult<Self> {
        let mut fields = Vec::new();
        let url = match p.mode {
            QuickMode::Everything | QuickMode::IdSymbolName => {
                if p.has_reference_fields() {
                    return Err(invalid("mode", "use references mode for reference fields"));
                }
                let query = text("query", p.query.as_deref().unwrap_or_default())?;
                let field = match p.mode {
                    QuickMode::IdSymbolName => "SYM",
                    _ if p.record_class.is_some() => "ALLTEXT",
                    _ => "all",
                };
                fields.push(("query", query.to_owned()));
                fields.push(("field", field.to_owned()));
                if let Some(class) = p.record_class {
                    fields.extend([
                        ("tab", "dataType_tab".into()),
                        ("fld", "fbxx-?".into()),
                        ("caller", "quicksearch".into()),
                        ("species", "Dmel".into()),
                        ("data_class", class.as_str().into()),
                    ]);
                } else {
                    fields.extend([("tab", "simple_tab".into()), ("view", "sum".into())]);
                }
                SEARCH
            }
            QuickMode::References => {
                if p.record_class
                    .is_some_and(|class| class != RecordClass::Reference)
                {
                    return Err(invalid("record_class", "references mode searches FBrf"));
                }
                for (name, arg, value) in [
                    ("author", "author", p.author.as_deref()),
                    ("year", "year", p.year.as_deref()),
                    ("abstract", "abstract", p.r#abstract.as_deref()),
                    ("journal", "journal", p.journal.as_deref()),
                    ("type", "type", p.r#type.as_deref()),
                    ("ID", "reference_id", p.reference_id.as_deref()),
                    ("all", "query", p.query.as_deref()),
                ] {
                    if let Some(value) = value {
                        let value = text(arg, value)?;
                        if value == "0" {
                            return Err(invalid(arg, "enter a nonzero reference search value"));
                        }
                        if arg == "year" && !YEAR.is_match(value) {
                            return Err(invalid(
                                "year",
                                "enter a four-digit year, range, inclusive < or > bound, or NOT exclusion",
                            ));
                        }
                        fields.push((name, value.to_owned()));
                    }
                }
                if fields.is_empty() {
                    return Err(invalid(
                        "query",
                        "provide at least one reference search field",
                    ));
                }
                fields.extend([
                    ("tab", "references_tab".into()),
                    ("db", "fbrf".into()),
                    ("field", "ALLTEXT".into()),
                    ("fld", "fbrf-?".into()),
                ]);
                REFERENCES
            }
            QuickMode::Disease | QuickMode::GeneGroup | QuickMode::Pathway | QuickMode::Complex => {
                if p.record_class.is_some() || p.has_reference_fields() {
                    return Err(invalid(
                        "mode",
                        "this tab takes search text and HitList filters",
                    ));
                }
                let query = text("query", p.query.as_deref().unwrap_or_default())?;
                fields.push(("query", query.to_owned()));
                let (url, tab, field) = match p.mode {
                    QuickMode::Disease => (DISEASE, "DO_tab", "cv-DOID"),
                    QuickMode::GeneGroup => (GENE_GROUP, "groups_tab", "fbgg-NAME"),
                    QuickMode::Pathway => (PATHWAY, "pathways_tab", "fbgg-PATHWAYS"),
                    QuickMode::Complex => (COMPLEX, "complexes_tab", "fbgg-COMPLEXES"),
                    _ => unreachable!("tab has its own route"),
                };
                fields.extend([("tab", tab.into()), ("fld", field.into())]);
                if p.mode != QuickMode::Disease {
                    fields.extend([("species", "all".into()), ("db", "fbgg".into())]);
                }
                url
            }
            QuickMode::ProteinDomain
            | QuickMode::Go
            | QuickMode::CuratedExpression
            | QuickMode::Phenotype
            | QuickMode::ExpressionDriver => {
                unreachable!("this tab has a separate website transport")
            }
        };
        // Let the website finish collecting before classification. Its optional
        // rows cap acts before classification and cannot establish completeness.
        Ok(Self {
            broad: p.broad_snapshot.is_some(),
            url: url.into(),
            fields,
        })
    }
}

fn parse_snapshot(html: &str, release: &str, broad: bool) -> ToolResult<Snapshot> {
    website::check_release(TOOL, html, release)?;
    let invalid_response = || unavailable("unrecognized FlyBase QuickSearch snapshot");
    let marker = "var FlyBaseHitList = ";
    let (_, tail) = html.split_once(marker).ok_or_else(invalid_response)?;
    let mut data = serde_json::Deserializer::from_str(tail).into_iter::<Snapshot>();
    let snapshot = data
        .next()
        .and_then(Result::ok)
        .ok_or_else(invalid_response)?;
    let rest = tail[data.byte_offset()..].trim_start();
    if !rest.starts_with(';')
        || rest.contains(marker)
        || snapshot.token.len() != 64
        || !snapshot
            .token
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || snapshot.filters.species.selected.len() > 15
    {
        return Err(invalid_response());
    }
    if snapshot.release != release {
        return Err(unavailable("could not verify the FlyBase website release"));
    }
    let ceiling = if broad {
        MAX_BROAD_MATCHES
    } else {
        MAX_MATCHES
    };
    if snapshot.total > ceiling {
        return Err(ToolError::LimitExceeded {
            tool: TOOL,
            message: if broad {
                "more than 350,000 matching records; narrow the text or search a single data class"
            } else {
                "more than 50,000 matching records; narrow the text or search a single data class"
            }
            .into(),
        });
    }
    Ok(snapshot)
}

fn facet_count<K: Ord>(
    counts: &BTreeMap<K, usize>,
    selected: &[K],
    opposite_unfiltered: bool,
    total: usize,
    filtered: usize,
) -> Option<usize> {
    let complete_sum = counts
        .values()
        .copied()
        .try_fold(0usize, usize::checked_add)?;
    let matching_sum = counts
        .iter()
        .filter(|(key, _)| selected.is_empty() || selected.contains(key))
        .map(|(_, count)| *count)
        .try_fold(0usize, usize::checked_add);
    (complete_sum <= total
        && (!opposite_unfiltered || complete_sum == total)
        && matching_sum == Some(filtered))
    .then_some(complete_sum)
}

fn parse_page(
    body: &str,
    snapshot: &Snapshot,
    request: &PageRequest<'_>,
    record_class: Option<RecordClass>,
) -> ToolResult<Page> {
    let invalid_response = || unavailable("unrecognized FlyBase QuickSearch result page");
    let result: PageResponse = serde_json::from_str(body).map_err(|_| invalid_response())?;
    if result.release != snapshot.release {
        return Err(unavailable("could not verify the FlyBase website release"));
    }
    let page = result.page;
    let filters = &request.filters;
    let expected_len = page
        .filtered
        .saturating_sub(request.offset)
        .min(request.limit);
    let species_matching = facet_count(
        &page.classes,
        filters.classes,
        filters.species.is_empty(),
        page.total,
        page.filtered,
    )
    .ok_or_else(invalid_response)?;
    let class_matching = facet_count(
        &page.species,
        filters.species,
        filters.classes.is_empty(),
        page.total,
        page.filtered,
    )
    .ok_or_else(invalid_response)?;
    // Each facet sums the rows matching the opposite filter. The filtered
    // rows are their intersection, so their union cannot exceed the snapshot.
    let union = species_matching
        .checked_add(class_matching)
        .and_then(|sum| sum.checked_sub(page.filtered));
    if page.total != snapshot.total
        || page.filtered > page.total
        || union.is_none_or(|count| count > page.total)
        || page.ids.len() != expected_len
        || page.categories.len() != expected_len
        || record_class
            .is_some_and(|class| page.classes.keys().any(|listed| !class.includes(*listed)))
    {
        return Err(invalid_response());
    }
    let mut seen_ids = BTreeSet::new();
    let mut page_classes = BTreeMap::new();
    let mut page_species = BTreeMap::new();
    for id in &page.ids {
        let class = RecordClass::of_id(id).ok_or_else(invalid_response)?;
        let species = *page.categories.get(id).ok_or_else(invalid_response)?;
        if !seen_ids.insert(id)
            || (!filters.classes.is_empty() && !filters.classes.contains(&class))
            || (!filters.species.is_empty() && !filters.species.contains(&species))
        {
            return Err(invalid_response());
        }
        let class_count = page_classes.entry(class).or_insert(0);
        *class_count += 1;
        let species_count = page_species.entry(species).or_insert(0);
        *species_count += 1;
        if page
            .classes
            .get(&class)
            .is_none_or(|total| *class_count > *total)
            || page
                .species
                .get(&species)
                .is_none_or(|total| *species_count > *total)
        {
            return Err(invalid_response());
        }
    }
    Ok(page)
}

async fn read_body(response: Response, media_type: &str, max_bytes: usize) -> ToolResult<String> {
    website::check_content_type(TOOL, &response, media_type)?;
    website::body(TOOL, response, max_bytes).await
}

async fn load_snapshot(form: &SearchForm, release: &str) -> ToolResult<Snapshot> {
    metrics::counter!("flybase_mcp_quick_search_website_requests_total", "request" => "search")
        .increment(1);
    let resp = website::client(TOOL)?
        .post(&form.url)
        .form(&form.fields)
        .send()
        .await
        .map_err(|_| unavailable("could not reach FlyBase QuickSearch"))?;
    let html = read_body(resp, "text/html", MAX_SEARCH_HTML).await?;
    parse_snapshot(&html, release, form.broad)
}

async fn load_page(
    snapshot: &Snapshot,
    options: PageOptions<'_>,
    url: &str,
) -> ToolResult<Option<Page>> {
    let request = PageRequest {
        token: &snapshot.token,
        offset: options.offset,
        limit: options.limit,
        filters: PageFilters {
            classes: options.classes,
            species: options
                .species
                .unwrap_or(&snapshot.filters.species.selected),
        },
    };
    metrics::counter!("flybase_mcp_quick_search_website_requests_total", "request" => "page")
        .increment(1);
    let response = website::client(TOOL)?
        .post(url)
        .json(&request)
        .send()
        .await
        .map_err(|_| unavailable("could not reach the FlyBase QuickSearch page service"))?;
    if response.status() == StatusCode::GONE {
        return Ok(None);
    }
    let body = read_body(response, "application/json", MAX_PAGE_JSON).await?;
    parse_page(&body, snapshot, &request, options.record_class).map(Some)
}

pub(super) fn validate_broad_request(p: &QuickParams) -> ToolResult<()> {
    let Some(value) = p.broad_snapshot.as_deref() else {
        return Ok(());
    };
    if !matches!(p.mode, QuickMode::Everything | QuickMode::IdSymbolName)
        || p.record_class.is_some()
    {
        return Err(invalid(
            "broad_snapshot",
            "use an unscoped Everything or ID/Symbol/Name search; result_classes and species_categories can filter the result",
        ));
    }
    if value == "open" && p.offset.unwrap_or(0) == 0 {
        return Ok(());
    }
    if value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Ok(());
    }
    Err(invalid(
        "broad_snapshot",
        "use open at offset 0, or the snapshot returned by a prior page",
    ))
}

fn continuation(
    form: &SearchForm,
    snapshot: &Snapshot,
    options: PageOptions<'_>,
) -> ToolResult<Option<String>> {
    let Some(requested) = options.broad_snapshot else {
        return Ok(None);
    };
    // The website token is content-addressed. Canonicalize filter sets so
    // equivalent filters in a different order preserve page continuity.
    let classes = options.classes.iter().collect::<BTreeSet<_>>();
    let species = options
        .species
        .unwrap_or(&snapshot.filters.species.selected)
        .iter()
        .collect::<BTreeSet<_>>();
    let binding = serde_json::to_vec(&(
        "flybase-quicksearch-v1",
        &snapshot.release,
        &snapshot.token,
        snapshot.total,
        &form.url,
        &form.fields,
        classes,
        species,
    ))
    .map_err(|_| unavailable("could not identify the FlyBase snapshot"))?;
    let token = format!("{:x}", Sha256::digest(binding));
    if requested != "open" && requested != token {
        return Err(invalid(
            "broad_snapshot",
            "search, filters or website membership changed; repeat the search at offset 0 using open",
        ));
    }
    Ok(Some(token))
}

async fn page_with_refresh(
    current: &Mutex<Snapshot>,
    form: &SearchForm,
    options: PageOptions<'_>,
    release: &str,
    url: &str,
) -> ToolResult<(Page, Option<String>)> {
    let first = current.lock().await.clone();
    let first_token = continuation(form, &first, options)?;
    if let Some(page) = load_page(&first, options, url).await? {
        return Ok((page, first_token));
    }
    let renewed = {
        let mut current = current.lock().await;
        if current.token == first.token {
            *current = load_snapshot(form, release).await?;
        }
        current.clone()
    };
    let renewed_token = continuation(form, &renewed, options)?;
    let page = load_page(&renewed, options, url)
        .await?
        .ok_or_else(|| unavailable("FlyBase QuickSearch snapshot expired; repeat the search"))?;
    Ok((page, renewed_token))
}

pub(super) async fn search(server: &FlyBaseServer, p: &QuickParams) -> ToolResult<CallToolResult> {
    let form = SearchForm::from_params(p)?;
    let offset = p.offset.unwrap_or_default() as usize;
    let limit = clamp_limit(p.limit) as usize;
    let classes = p.result_classes.as_deref().unwrap_or_default();
    let species = p.species_categories.as_deref();
    if classes.len() > 35 || species.is_some_and(|values| values.len() > 15) {
        return Err(invalid(
            "filters",
            "use up to 35 result classes and 15 species categories",
        ));
    }
    let class = match p.mode {
        QuickMode::References => Some(RecordClass::Reference),
        QuickMode::GeneGroup | QuickMode::Pathway | QuickMode::Complex => {
            Some(RecordClass::GeneGroup)
        }
        _ => p.record_class,
    };
    let options = PageOptions {
        broad_snapshot: p.broad_snapshot.as_deref(),
        classes,
        species,
        offset,
        limit,
        record_class: class,
    };

    let _broad_permit = if form.broad {
        Some(
            BROAD_REQUEST
                .try_acquire()
                .map_err(|_| unavailable("another broad QuickSearch is running; retry shortly"))?,
        )
    } else {
        None
    };
    let _permit = server.limits.website(TOOL).await?;
    let (page, continuation) = tokio::time::timeout(REQUEST_BUDGET, async {
        let cache = SNAPSHOTS
            .try_get_with((server.release.clone(), form.clone()), async {
                load_snapshot(&form, &server.release)
                    .await
                    .map(|snapshot| Arc::new(Mutex::new(snapshot)))
            })
            .await
            .map_err(|error| (*error).clone())?;
        page_with_refresh(&cache, &form, options, &server.release, PAGE).await
    })
    .await
    .map_err(|_| unavailable("FlyBase QuickSearch request timed out"))??;

    let next_offset = offset.saturating_add(page.ids.len());
    let response = Envelope::new(TOOL, &server.release)
        .summary(format!(
            "{} matching FlyBase records after filters ({} before filters); returning {}.",
            page.filtered,
            page.total,
            page.ids.len()
        ))
        .field("mode", json!(p.mode))
        .field("total", json!(page.total))
        .field("filtered_total", json!(page.filtered))
        .field("class_counts", json!(page.classes))
        .field("species_counts", json!(page.species))
        .field("categories", json!(page.categories))
        .field("offset", json!(offset))
        .field(
            "next_offset",
            json!((next_offset < page.filtered).then_some(next_offset)),
        )
        .field("ids", json!(page.ids));
    Ok(match continuation {
        Some(token) => response.field("broad_snapshot", json!(token)),
        None => response,
    }
    .finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Form, Json, Router, response::Html, routing::post};
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const RELEASE: &str = "FB2026_03";
    const GENE: &str = "FBgn0001085";

    fn snapshot_html(token: &str, total: usize, release: &str) -> String {
        let hitlist = json!({
            "search_snapshot": token,
            "total": total,
            "release": release,
            "filters": {"species": {"selected": ["dmel", "hsap", "other"]}}
        });
        format!(
            r#"<script>var FlyBaseHitList = {hitlist};</script>
<strong id="release">version {release}, released September 17, 2026</strong>"#
        )
    }

    #[test]
    fn form_routes_and_reference_fields() {
        let params = |v| serde_json::from_value::<QuickParams>(v).unwrap();
        let simple = SearchForm::from_params(&params(json!({
            "mode": "everything", "query": "insulin-like peptide", "record_class": "FBgn",
            "result_classes": ["FBrf"], "species_categories": ["dmel"]
        })))
        .unwrap();
        assert_eq!(simple.url, SEARCH);
        assert!(simple.fields.contains(&("data_class", "FBgn".into())));
        assert!(simple.fields.contains(&("field", "ALLTEXT".into())));
        assert!(
            simple
                .fields
                .iter()
                .all(|(key, _)| !["result_classes", "species_categories", "rows"].contains(key))
        );
        let names = SearchForm::from_params(&params(json!({
            "mode": "id_symbol_name", "query": "smo*"
        })))
        .unwrap();
        assert!(names.fields.contains(&("field", "SYM".into())));

        let references = SearchForm::from_params(&params(json!({
            "mode": "references",
            "query": "Notch",
            "author": "Nusslein-Volhard NOT Wieschaus",
            "year": "NOT 1980-1984",
            "abstract": "segment number and polarity",
            "journal": "Nature",
            "type": "paper",
            "reference_id": "10.1038/287795a0"
        })))
        .unwrap();
        assert_eq!(references.url, REFERENCES);
        for (key, value) in [
            ("all", "Notch"),
            ("author", "Nusslein-Volhard NOT Wieschaus"),
            ("year", "NOT 1980-1984"),
            ("abstract", "segment number and polarity"),
            ("journal", "Nature"),
            ("type", "paper"),
            ("ID", "10.1038/287795a0"),
        ] {
            assert!(references.fields.contains(&(key, value.into())));
        }
        for year in ["1980", "1980-1982", "<1980", "> 1980", "!1980", "not 1980"] {
            assert!(
                SearchForm::from_params(&params(json!({"mode": "references", "year": year})))
                    .is_ok(),
                "{year}"
            );
        }
        for invalid in [
            json!({"mode": "everything", "query": "*"}),
            json!({"mode": "id_symbol_name", "query": "a\nb"}),
            json!({"mode": "everything", "query": "wg", "author": "Smith"}),
            json!({"mode": "references"}),
            json!({"mode": "references", "query": "0"}),
            json!({"mode": "references", "year": "latest"}),
            json!({"mode": "references", "year": ">1980 anything"}),
            json!({"mode": "references", "query": "Nature", "record_class": "FBgn"}),
        ] {
            assert!(
                SearchForm::from_params(&params(invalid.clone())).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn dedicated_tabs_use_their_own_routes_and_hitlist_filters() {
        let params = |value| serde_json::from_value::<QuickParams>(value).unwrap();
        for (mode, url, field) in [
            ("disease", DISEASE, "cv-DOID"),
            ("gene_group", GENE_GROUP, "fbgg-NAME"),
            ("pathway", PATHWAY, "fbgg-PATHWAYS"),
            ("complex", COMPLEX, "fbgg-COMPLEXES"),
        ] {
            let form = SearchForm::from_params(&params(json!({
                "mode": mode, "query": "wg", "result_classes": ["FBgg"]
            })))
            .unwrap();
            assert_eq!(form.url, url);
            assert!(form.fields.contains(&("fld", field.into())));
            assert!(form.fields.iter().all(|(key, _)| *key != "rows"));
            assert!(form.fields.iter().all(|(key, _)| *key != "result_classes"));
            assert!(
                SearchForm::from_params(&params(json!({
                    "mode": mode, "query": "wg", "record_class": "FBgg"
                })))
                .is_err()
            );
            assert!(
                SearchForm::from_params(&params(json!({
                    "mode": mode, "query": "wg", "year": "2026"
                })))
                .is_err()
            );
        }
    }

    #[test]
    fn validates_snapshot_body_and_result_ceiling() {
        let token = "a".repeat(64);
        let normal = snapshot_html(&token, MAX_MATCHES, RELEASE);
        assert_eq!(
            parse_snapshot(&normal, RELEASE, false).unwrap().total,
            MAX_MATCHES
        );
        let empty = snapshot_html(&token, 0, RELEASE);
        assert_eq!(parse_snapshot(&empty, RELEASE, false).unwrap().total, 0);
        assert!(matches!(
            parse_snapshot(
                &snapshot_html(&token, MAX_MATCHES + 1, RELEASE),
                RELEASE,
                false
            ),
            Err(ToolError::LimitExceeded { .. })
        ));
        assert!(parse_snapshot(&normal, "FB2026_04", false).is_err());
        assert!(parse_snapshot(&normal.replace(&token, "invalid"), RELEASE, false).is_err());
        assert!(parse_snapshot(&format!("{normal}{normal}"), RELEASE, false).is_err());
        assert!(parse_snapshot(&normal.replace(';', ""), RELEASE, false).is_err());
        let declaration = normal.split_once("</script>").unwrap().0;
        assert!(
            parse_snapshot(&format!("{declaration}</script>{normal}"), RELEASE, false).is_err()
        );
        let embedded = normal.replacen(
            r#""total":"#,
            r#""query":{"term":"var FlyBaseHitList = pathway"},"total":"#,
            1,
        );
        assert_ne!(embedded, normal);
        assert!(parse_snapshot(&embedded, RELEASE, false).is_ok());
        let mismatched_body =
            normal.replacen(r#""release":"FB2026_03""#, r#""release":"FB2026_04""#, 1);
        assert!(parse_snapshot(&mismatched_body, RELEASE, false).is_err());
    }

    #[tokio::test]
    async fn collection_limit_is_applied_after_the_website_classifies_all_rows() {
        let app = Router::new().route(
            "/open",
            post(|Form(fields): Form<BTreeMap<String, String>>| async move {
                // A row before the raw cutoff is unclassifiable. The valid
                // row beyond it must still count toward the MCP ceiling.
                let classified_total = if fields.contains_key("rows") {
                    MAX_MATCHES
                } else {
                    MAX_MATCHES + 1
                };
                Html(snapshot_html(&"a".repeat(64), classified_total, RELEASE))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/open", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let params = serde_json::from_value::<QuickParams>(json!({
            "mode": "everything", "query": "UAS"
        }))
        .unwrap();
        let mut form = SearchForm::from_params(&params).unwrap();
        form.url = url;
        assert!(matches!(
            load_snapshot(&form, RELEASE).await,
            Err(ToolError::LimitExceeded { .. })
        ));
        task.abort();
    }

    fn page_response(id: &str, species: &str) -> Value {
        let class = RecordClass::of_id(id).unwrap().as_str();
        json!({
            "release": RELEASE,
            "page": {
                "total": 3,
                "filtered": 1,
                "classes": {(class): 1, "FBrf": 1},
                "species": {(species): 1, "hsap": 1},
                "ids": [id],
                "categories": {(id): species}
            }
        })
    }

    #[test]
    fn validates_filtered_page_ids_and_facets() {
        let token = "a".repeat(64);
        let snapshot = parse_snapshot(&snapshot_html(&token, 3, RELEASE), RELEASE, false).unwrap();
        let req = PageRequest {
            token: &token,
            offset: 0,
            limit: 1,
            filters: PageFilters {
                classes: &[RecordClass::Gene],
                species: &[SpeciesCategory::Dmel],
            },
        };
        let good = page_response(GENE, "dmel");
        let page = parse_page(&good.to_string(), &snapshot, &req, None).unwrap();
        assert_eq!(page.ids, [GENE]);
        assert_eq!(page.filtered, 1);
        assert!(parse_page(&good.to_string(), &snapshot, &req, Some(RecordClass::Gene)).is_err());
        let mut bad_release = good.clone();
        bad_release["release"] = json!("FB2026_04");
        let mut bad_facet = good.clone();
        bad_facet["page"]["classes"]["FBgn"] = json!(2);
        let mut too_many_classes = good.clone();
        too_many_classes["page"]["classes"]["FBrf"] = json!(3);
        let mut too_many_species = good.clone();
        too_many_species["page"]["species"]["hsap"] = json!(3);
        let mut impossible_union = good.clone();
        impossible_union["page"]["classes"]["FBrf"] = json!(2);
        let mut bad_length = good.clone();
        bad_length["page"]["ids"] = json!([]);
        let mut wrong_category = good.clone();
        wrong_category["page"]["categories"][GENE] = json!("hsap");
        for bad in [
            bad_release,
            bad_facet,
            too_many_classes,
            too_many_species,
            impossible_union,
            bad_length,
            wrong_category,
        ] {
            assert!(parse_page(&bad.to_string(), &snapshot, &req, None).is_err());
        }
        let no_species_filter = PageRequest {
            token: &token,
            offset: 0,
            limit: 1,
            filters: PageFilters {
                classes: &[RecordClass::Gene],
                species: &[],
            },
        };
        assert!(parse_page(&good.to_string(), &snapshot, &no_species_filter, None).is_err());
        let past_end = PageRequest { offset: 5, ..req };
        let mut last = good;
        last["page"]["ids"] = json!([]);
        last["page"]["categories"] = json!({});
        assert!(
            parse_page(&last.to_string(), &snapshot, &past_end, None)
                .unwrap()
                .ids
                .is_empty()
        );
        assert!(RecordClass::TransgenicConstruct.includes(RecordClass::MolecularSegment));
        assert!(!RecordClass::MolecularSegment.includes(RecordClass::TransgenicConstruct));
        assert_eq!(
            RecordClass::of_id("GO:0007219"),
            Some(RecordClass::GeneOntology)
        );
        assert_eq!(RecordClass::of_id("FBgn0001085/query"), None);
    }

    #[test]
    fn requires_record_specific_separators_in_snapshot_ids() {
        for (canonical, class) in [
            ("CHEBI:50906", RecordClass::Chebi),
            ("DOID:1289", RecordClass::Doid),
            ("FBab0000001", RecordClass::Aberration),
            ("FBal0018482", RecordClass::Allele),
            ("FBba0000025", RecordClass::Balancer),
            ("FBbi:00000009", RecordClass::ImagingMethod),
            ("FBbt:00004729", RecordClass::Anatomy),
            ("FBch0000001", RecordClass::Chemical),
            ("FBcl0197470", RecordClass::Clone),
            ("FBco0000119", RecordClass::SplitSystemCombination),
            ("FBcv:0000013", RecordClass::FlyBaseOntology),
            ("FBdv:00005289", RecordClass::Development),
            ("FBgg0000040", RecordClass::GeneGroup),
            ("FBgn0004647", RecordClass::Gene),
            ("FBhh0000001", RecordClass::DiseaseModel),
            ("FBig0000104993", RecordClass::Interaction),
            ("FBim0000001", RecordClass::Image),
            ("FBlc0000206", RecordClass::Dataset),
            ("FBmc0000001", RecordClass::MolecularConstruct),
            ("FBms0000002", RecordClass::MolecularSegment),
            ("FBpp0075485", RecordClass::Polypeptide),
            ("FBrf0049566", RecordClass::Reference),
            ("FBsf0000000001", RecordClass::SequenceFeature),
            ("FBsn0000001", RecordClass::Strain),
            ("FBst0031249", RecordClass::Stock),
            ("FBsv:0000002", RecordClass::StockOntology),
            ("FBtc0000001", RecordClass::CellLine),
            ("FBte0000037", RecordClass::NaturalTransposon),
            ("FBti0130900", RecordClass::Insertion),
            ("FBto0000001", RecordClass::ExperimentalTool),
            ("FBtp0055014", RecordClass::TransgenicConstruct),
            ("FBtr0079432", RecordClass::Transcript),
            ("GO:0007219", RecordClass::GeneOntology),
            ("MI:0018", RecordClass::MolecularInteractionOntology),
            ("SO:0000704", RecordClass::SequenceOntology),
        ] {
            assert_eq!(RecordClass::of_id(canonical), Some(class), "{canonical}");
            let prefix = class.as_str();
            let accession = canonical.strip_prefix(prefix).unwrap();
            let malformed = match accession.strip_prefix(':') {
                Some(number) => format!("{prefix}{number}"),
                None => format!("{prefix}:{accession}"),
            };
            assert_eq!(RecordClass::of_id(&malformed), None, "{malformed}");
        }

        let snapshot =
            parse_snapshot(&snapshot_html(&"a".repeat(64), 1, RELEASE), RELEASE, false).unwrap();
        let request = PageRequest {
            token: &snapshot.token,
            offset: 0,
            limit: 1,
            filters: PageFilters {
                classes: &[],
                species: &[],
            },
        };
        for (canonical, malformed) in [("GO:0007219", "GO0007219"), (GENE, "FBgn:0001085")] {
            let mut page = page_response(canonical, "dmel");
            let class = RecordClass::of_id(canonical).unwrap().as_str();
            page["page"]["total"] = json!(1);
            page["page"]["classes"] = json!({(class): 1});
            page["page"]["species"] = json!({"dmel": 1});
            assert!(parse_page(&page.to_string(), &snapshot, &request, None).is_ok());
            let malformed_page = page.to_string().replace(canonical, malformed);
            assert!(parse_page(&malformed_page, &snapshot, &request, None).is_err());
        }
    }

    #[test]
    fn rejects_page_ids_that_outnumber_their_facet_counts() {
        let snapshot =
            parse_snapshot(&snapshot_html(&"a".repeat(64), 3, RELEASE), RELEASE, false).unwrap();
        let mut result = page_response(GENE, "dmel");
        result["page"]["filtered"] = json!(2);
        result["page"]["ids"] = json!([GENE, "FBgn0003444"]);
        result["page"]["categories"] = json!({(GENE): "dmel", "FBgn0003444": "dmel"});
        let request = PageRequest {
            token: &snapshot.token,
            offset: 0,
            limit: 2,
            filters: PageFilters {
                classes: &[],
                species: &[SpeciesCategory::Dmel],
            },
        };
        result["page"]["species"]["dmel"] = json!(2);
        assert!(parse_page(&result.to_string(), &snapshot, &request, None).is_err());
        result["page"]["classes"] = json!({"FBgn": 2, "FBrf": 1});
        result["page"]["species"]["dmel"] = json!(1);
        let request = PageRequest {
            filters: PageFilters {
                classes: &[RecordClass::Gene],
                species: &[],
            },
            ..request
        };
        assert!(parse_page(&result.to_string(), &snapshot, &request, None).is_err());
        result["page"]["categories"]["FBgn0003444"] = json!("hsap");
        assert!(parse_page(&result.to_string(), &snapshot, &request, None).is_ok());
    }

    #[test]
    fn broad_requests_are_opt_in_and_limited_to_the_two_general_forms() {
        let check = |v| validate_broad_request(&serde_json::from_value::<QuickParams>(v).unwrap());
        for mode in ["everything", "id_symbol_name"] {
            assert!(check(json!({"mode":mode,"query":"UAS","broad_snapshot":"open"})).is_ok());
            assert!(
                check(json!({"mode":mode,"offset":50_000,"broad_snapshot":"a".repeat(64)})).is_ok()
            );
        }
        for v in [
            json!({"mode":"everything","offset":50_000,"broad_snapshot":"open"}),
            json!({"mode":"everything","broad_snapshot":"A".repeat(64)}),
            json!({"mode":"id_symbol_name","record_class":"FBgn","broad_snapshot":"open"}),
            json!({"mode":"protein_domain","broad_snapshot":"open"}),
        ] {
            assert!(check(v).is_err());
        }
        let token = "a".repeat(64);
        let html = snapshot_html(&token, MAX_BROAD_MATCHES, RELEASE);
        assert!(parse_snapshot(&html, RELEASE, true).is_ok());
        assert!(parse_snapshot(&html, RELEASE, false).is_err());
        assert!(
            parse_snapshot(
                &snapshot_html(&token, MAX_BROAD_MATCHES + 1, RELEASE),
                RELEASE,
                true
            )
            .is_err()
        );
    }

    #[test]
    fn broad_continuation_binds_form_membership_and_effective_filters() {
        let html = snapshot_html(&"a".repeat(64), 166936, RELEASE);
        let snap = parse_snapshot(&html, RELEASE, true).unwrap();
        let params = serde_json::from_value(
            json!({"mode":"everything","query":"UAS","broad_snapshot":"open"}),
        )
        .unwrap();
        let mut form = SearchForm::from_params(&params).unwrap();
        let options = PageOptions {
            broad_snapshot: Some("open"),
            classes: &[RecordClass::Gene, RecordClass::Stock],
            species: None,
            offset: 0,
            limit: 1,
            record_class: None,
        };
        let token = continuation(&form, &snap, options).unwrap().unwrap();
        let same = PageOptions {
            broad_snapshot: Some(&token),
            classes: &[RecordClass::Stock, RecordClass::Gene, RecordClass::Stock],
            species: Some(&[
                SpeciesCategory::Other,
                SpeciesCategory::Hsap,
                SpeciesCategory::Dmel,
            ]),
            offset: 50_000,
            limit: 3,
            ..options
        };
        assert_eq!(
            continuation(&form, &snap, same).unwrap(),
            Some(token.clone())
        );
        assert!(
            continuation(
                &form,
                &snap,
                PageOptions {
                    species: Some(&[]),
                    ..same
                }
            )
            .is_err()
        );
        assert!(
            continuation(
                &form,
                &snap,
                PageOptions {
                    classes: &[],
                    ..same
                }
            )
            .is_err()
        );
        form.fields.push(("query", "different".into()));
        assert!(continuation(&form, &snap, same).is_err());
    }

    #[tokio::test]
    async fn expired_snapshot_reopens_once_and_checks_the_new_page() {
        check_expired_snapshot(false, true).await;
        check_expired_snapshot(true, false).await;
        check_expired_snapshot(true, true).await;
    }

    async fn check_expired_snapshot(broad: bool, rotate: bool) {
        let old_token = "a".repeat(64);
        let new_token = if rotate {
            "b".repeat(64)
        } else {
            old_token.clone()
        };
        let initial =
            parse_snapshot(&snapshot_html(&old_token, 3, RELEASE), RELEASE, false).unwrap();
        let reopened = snapshot_html(&new_token, 3, RELEASE);
        let starts = Arc::new(AtomicUsize::new(0));
        let pages = Arc::new(AtomicUsize::new(0));
        let first_token = old_token.clone();
        let second_token = new_token.clone();
        let app = Router::new()
            .route(
                "/open",
                post({
                    let starts = starts.clone();
                    move || {
                        starts.fetch_add(1, Ordering::Relaxed);
                        let html = reopened.clone();
                        async move { Html(html) }
                    }
                }),
            )
            .route(
                "/page",
                post({
                    let pages = pages.clone();
                    move |Json(request): Json<Value>| {
                        let call = pages.fetch_add(1, Ordering::Relaxed);
                        assert_eq!(
                            request["token"],
                            if call == 0 {
                                &first_token
                            } else {
                                &second_token
                            }
                            .as_str()
                        );
                        assert_eq!(request["filters"]["species"], json!(["dmel"]));
                        async move {
                            if call == 0 {
                                Err(axum::http::StatusCode::GONE)
                            } else {
                                Ok(Json(page_response(GENE, "dmel")))
                            }
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let snapshot = Mutex::new(initial);
        let form = SearchForm {
            broad,
            url: format!("{base}/open"),
            fields: Vec::new(),
        };
        let options = PageOptions {
            broad_snapshot: broad.then_some("open"),
            classes: &[RecordClass::Gene],
            species: Some(&[SpeciesCategory::Dmel]),
            offset: 0,
            limit: 1,
            record_class: None,
        };
        let expected = continuation(&form, &*snapshot.lock().await, options).unwrap();
        let options = PageOptions {
            broad_snapshot: expected.as_deref(),
            ..options
        };
        let result =
            page_with_refresh(&snapshot, &form, options, RELEASE, &format!("{base}/page")).await;
        if broad && rotate {
            assert!(result.is_err());
            assert_eq!(pages.load(Ordering::Relaxed), 1);
        } else {
            let (page, token) = result.unwrap();
            assert_eq!(page.ids, [GENE]);
            assert_eq!(token, expected);
            assert_eq!(pages.load(Ordering::Relaxed), 2);
        }
        assert_eq!(snapshot.lock().await.token, new_token);
        assert_eq!(starts.load(Ordering::Relaxed), 1);
        task.abort();
    }
}
