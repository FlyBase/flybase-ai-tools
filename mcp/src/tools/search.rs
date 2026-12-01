use crate::backends::cache::ResponseCache;
use crate::{
    backends::{record_xrefs::id_prefix, species::normalize_species},
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, complete, cv_term_link, report_link},
    server::FlyBaseServer,
    tools::resolve::like_escape,
};
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const TOOL: &str = "search";
const REFERENCE_ID_PAGE_MAX: u32 = 5000;

#[derive(Deserialize, Serialize, JsonSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchClass {
    Gene,
    Allele,
    Insertion,
    Construct,
    Aberration,
    Balancer,
    GeneGroup,
    DiseaseModel,
    Stock,
    Ortholog,
    SplitSystemCombination,
    CellLine,
    Library,
    Strain,
    Reference,
    CvTerm,
}

/// Detailed search calls may page through this many rows.
pub const MAX_OFFSET: i64 = 10_000;

impl SearchClass {
    fn as_str(self) -> &'static str {
        match self {
            Self::Gene => "gene",
            Self::Allele => "allele",
            Self::Insertion => "insertion",
            Self::Construct => "construct",
            Self::Aberration => "aberration",
            Self::Balancer => "balancer",
            Self::GeneGroup => "gene_group",
            Self::DiseaseModel => "disease_model",
            Self::Stock => "stock",
            Self::Ortholog => "ortholog",
            Self::SplitSystemCombination => "split_system_combination",
            Self::CellLine => "cell_line",
            Self::Library => "library",
            Self::Strain => "strain",
            Self::Reference => "reference",
            Self::CvTerm => "cv_term",
        }
    }
}

#[derive(Deserialize, Serialize, JsonSchema, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
pub enum SearchFormat {
    #[default]
    Hits,
    Ids,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchParams {
    /// Free text, at least 2 characters. For references matches literal text in titles and short citations. Use an empty string to browse with has_graphical_abstract=true.
    pub query: String,
    /// Restrict to one class. Omit to search genes, alleles, and other entities together (references and CV terms only when asked for).
    pub data_class: Option<SearchClass>,
    /// FlyBase species abbreviation such as Dmel. Default: any.
    pub species: Option<String>,
    /// Reference search only: author surname.
    pub author: Option<String>,
    /// Reference search only: publication year.
    pub year: Option<u32>,
    /// Set true with data_class=reference to select records with a graphical abstract in this release.
    pub has_graphical_abstract: Option<bool>,
    /// Default hits returns details. With data_class=reference, ids returns only FBrf IDs in the same order.
    pub format: Option<SearchFormat>,
    /// Hits per page (default 25, max 100). For format=ids, from 1 to 5000 (default 1000).
    pub limit: Option<u32>,
    /// Hits to skip; offset + limit may not exceed 10,000. Omit with format=ids.
    pub offset: Option<u32>,
    /// With format=ids, pass next_cursor from the previous result with the same query and filters.
    pub cursor: Option<String>,
}

fn invalid(arg: &'static str, message: impl Into<String>) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
}

fn cursor_scope(
    release: &str,
    query: &str,
    author: Option<&str>,
    year: Option<u32>,
    has_graphical_abstract: bool,
) -> String {
    let scope = json!([
        "reference_ids_v1",
        release,
        query,
        author,
        year,
        has_graphical_abstract,
    ]);
    format!("{:x}", Sha256::digest(scope.to_string()))
}

/// Where a hit's page lives: the CV report for vocabulary terms, the report page for FlyBase IDs.
fn hit_link(id: &str, data_class: &str) -> Option<String> {
    if data_class == "cv_term" {
        Some(cv_term_link(id))
    } else if id.starts_with("FB") {
        Some(report_link(id))
    } else {
        None
    }
}

#[tool_router(router = tool_router_search, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "search",
        description = "Free-text search over FlyBase symbols, names, synonyms, vocabulary terms, and reference titles and short citations. Reference search supports author surname and publication year filters. Use data_class=reference, has_graphical_abstract=true and query=\"\" to browse the release's graphical abstract catalog, or supply text to narrow it. Reference results sort by stored publication year descending, missing years last, and then by ID. To enumerate all matching FBrf IDs, set format=ids and follow next_cursor with the same query and filters until it is null. Detailed hits use offset and are bounded to the first 10,000 hits. Use filter_hitlist with reference_query to search text over a supplied publication list. Use resolve when you already know the exact symbol or ID."
    )]
    pub async fn search(
        &self,
        Parameters(p): Parameters<SearchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        const T: &str = TOOL;
        let started = std::time::Instant::now();
        let res = async {
            let key = ResponseCache::key(T, &p);
            self.caches
                .response
                .get_or_else(key, async {
                    let _permit = self.limits.light(T).await?;
                    self.search_impl(p).await
                })
                .await
        }
        .await;
        Ok(complete(T, started, res))
    }

    async fn search_impl(&self, p: SearchParams) -> ToolResult<CallToolResult> {
        const T: &str = TOOL;
        let q = p.query.trim();
        let n_chars = q.chars().count();
        let has_graphical_abstract = p.has_graphical_abstract.unwrap_or(false);
        let references = p.data_class == Some(SearchClass::Reference);
        if has_graphical_abstract && !references {
            return Err(invalid(
                "has_graphical_abstract",
                "requires data_class=reference",
            ));
        }
        let browse_graphical_abstracts = has_graphical_abstract && q.is_empty();
        if !browse_graphical_abstracts && (n_chars < 2 || q.len() > 200) {
            return Err(invalid(
                "query",
                "must be at least 2 characters and at most 200 bytes",
            ));
        }
        let ids_only = matches!(p.format.unwrap_or_default(), SearchFormat::Ids);
        if ids_only {
            if !references || p.species.is_some() {
                return Err(invalid(
                    "format",
                    "ids requires data_class=reference and no species filter",
                ));
            }
            if p.offset.is_some() {
                return Err(invalid(
                    "offset",
                    "omit offset with format=ids; use next_cursor to continue",
                ));
            }
        } else if p.cursor.is_some() {
            return Err(invalid("cursor", "requires format=ids"));
        }
        let limit = if ids_only {
            let limit = p.limit.unwrap_or(1000);
            if !(1..=REFERENCE_ID_PAGE_MAX).contains(&limit) {
                return Err(invalid(
                    "limit",
                    format!("must be between 1 and {REFERENCE_ID_PAGE_MAX}"),
                ));
            }
            i64::from(limit)
        } else {
            clamp_limit(p.limit)
        };
        let offset = i64::from(p.offset.unwrap_or(0));
        if offset + limit > MAX_OFFSET {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "offset",
                message: format!(
                    "offset + limit may not exceed {MAX_OFFSET}; narrow the query instead"
                ),
            });
        }
        let species = match &p.species {
            Some(s) => Some(normalize_species(&self.chado, T, s).await?),
            None => None,
        };
        let fetch = limit + 1;
        let year = p.year.map(|y| y.to_string());
        let escaped = like_escape(q);
        // A query with no letters or digits has no trigrams, so it cannot use the trigram indexes and would
        // force a sequential scan; it also cannot match anything useful. Answer with no hits instead.
        let searchable = browse_graphical_abstracts || q.chars().any(char::is_alphanumeric);
        let scope = ids_only.then(|| {
            cursor_scope(
                &self.release,
                q,
                p.author.as_deref(),
                p.year,
                has_graphical_abstract,
            )
        });
        let after = p.cursor.as_deref().map(|token| {
                token.split_once(':')
                    .filter(|(prefix, id)| Some(*prefix) == scope.as_deref() &&
                        id.len() == 11 && id_prefix(id) == Some("FBrf"))
                    .map(|(_, id)| id)
                    .ok_or_else(|| invalid("cursor", "use next_cursor from the same reference query, filters and FlyBase release"))
            }).transpose()?;
        let reference_rows = if references && searchable {
            let author = p.author.as_deref().map(like_escape);
            let text = (!browse_graphical_abstracts).then_some(escaped.as_str());
            self.chado
                .query(
                    T,
                    "search/references",
                    &[
                        &text,
                        &author,
                        &year,
                        &fetch,
                        &offset,
                        &after,
                        &ids_only,
                        &has_graphical_abstract,
                    ],
                )
                .await?
        } else {
            Vec::new()
        };
        if let Some(scope) = scope {
            let ids: Vec<String> = reference_rows
                .iter()
                .take(limit as usize)
                .map(|r| r.get("uniquename"))
                .collect();
            let next_cursor = (reference_rows.len() > ids.len())
                .then(|| format!("{scope}:{}", ids.last().expect("nonempty page")));
            return Ok(Envelope::new(T, &self.release)
                .summary(format!("{} matching reference IDs.", ids.len()))
                .field("ids", json!(ids))
                .field("has_more", json!(next_cursor.is_some()))
                .field("next_cursor", json!(next_cursor))
                .finish());
        }
        let hits: Vec<Value> = if !searchable {
            Vec::new()
        } else {
            match p.data_class {
                Some(SearchClass::Reference) => reference_rows.iter()
                        .map(|r| {
                            let match_kind = if browse_graphical_abstracts { "graphical_abstract" } else { "substring" };
                            json!({"id": r.get::<_, String>("uniquename"), "name": r.get::<_, Option<String>>("title"), "symbol": r.get::<_, Option<String>>("miniref"),
                                   "year": r.get::<_, Option<String>>("pyear"), "authors": r.get::<_, Option<String>>("authors"), "data_class": "reference", "species": Value::Null, "match_kind": match_kind})
                        })
                        .collect(),
                Some(SearchClass::CvTerm) => {
                    let rows = self
                        .chado
                        .query(T, "search/terms", &[&q, &fetch, &offset, &escaped])
                        .await?;
                    rows.iter()
                        .map(|r| {
                            json!({"id": format!("{}:{}", r.get::<_, String>("db"), r.get::<_, String>("accession")), "name": r.get::<_, String>("name"), "symbol": Value::Null,
                                   "vocabulary": r.get::<_, String>("cv"), "definition": r.get::<_, Option<String>>("definition"), "data_class": "cv_term", "species": Value::Null, "match_kind": r.get::<_, String>("match_kind")})
                        })
                        .collect()
                }
                other => {
                    let class = other.map(SearchClass::as_str);
                    let prefix_only = n_chars < 3;
                    let rows = self
                        .chado
                        .query(
                            T,
                            "search/names",
                            &[
                                &q,
                                &species,
                                &class,
                                &fetch,
                                &offset,
                                &prefix_only,
                                &escaped,
                            ],
                        )
                        .await?;
                    rows.iter()
                        .map(|r| {
                            json!({"id": r.get::<_, String>("entity_id"), "symbol": r.get::<_, Option<String>>("current_symbol"), "name": r.get::<_, String>("matched"),
                                   "data_class": r.get::<_, String>("data_class"), "species": r.get::<_, Option<String>>("species"), "match_kind": r.get::<_, String>("match_kind")})
                        })
                        .collect()
                }
            }
        };
        let has_more = hits.len() as i64 > limit;
        let hits: Vec<Value> = hits
            .into_iter()
            .take(limit as usize)
            .map(|mut h| {
                let link = hit_link(
                    h["id"].as_str().unwrap_or(""),
                    h["data_class"].as_str().unwrap_or(""),
                );
                h["link"] = json!(link);
                h
            })
            .collect();
        let label = if browse_graphical_abstracts {
            "the graphical abstract catalog".into()
        } else {
            format!("'{q}'")
        };
        let summary = if hits.is_empty() {
            format!("No hits for {label}.")
        } else {
            let more = if has_more && offset + limit == MAX_OFFSET {
                ", more matches beyond the detailed search window"
            } else if has_more {
                ", more available with offset"
            } else {
                ""
            };
            format!(
                "{} hit(s) for {label}{more}; first: {} ({}).",
                hits.len(),
                hits[0]["id"].as_str().unwrap_or(""),
                hits[0]["name"].as_str().unwrap_or("")
            )
        };
        let mut env = Envelope::new(T, &self.release)
            .summary(summary)
            .field("hits", json!(hits))
            .field("has_more", json!(has_more))
            .field("offset", json!(offset));
        if let Some(link) = hits.first().and_then(|h| h["link"].as_str()) {
            env = env.link("first_report", link.to_string());
        }
        Ok(env.finish())
    }
}
