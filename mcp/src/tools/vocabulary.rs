mod annotations;
mod go_evidence;

use crate::backends::{cache::ResponseCache, release_terms::ReleaseTerms};
use crate::{
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, complete, cv_term_link},
    report::{
        ReportType,
        cvterm::{CvTerm, canonical_term_id},
        section_error,
    },
    server::FlyBaseServer,
    tools::{resolve::like_escape, search::MAX_OFFSET},
};
use annotations::AnnotationView;
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Deserialize, Serialize, JsonSchema, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Vocabulary {
    /// Gene Ontology: biological process, molecular function, cellular component.
    Go,
    /// FlyBase anatomy (FBbt).
    Anatomy,
    /// FlyBase developmental stages (FBdv).
    Development,
    /// Disease Ontology (DOID).
    Disease,
    /// Sequence Ontology (SO).
    Sequence,
    /// FlyBase miscellaneous CV (FBcv): phenotypic classes, experimental assays, and so on.
    Misc,
    /// PSI-MI interaction detection methods and roles.
    PsiMi,
    /// FlyBase stock vocabulary (FBsv).
    Stock,
    /// FlyBase release slice of ChEBI Application and Biological Role terms.
    Chebi,
    /// Imaging Methods (FBbi) terms in this FlyBase release.
    Fbbi,
}

impl Vocabulary {
    pub const ALL: &[Vocabulary] = &[
        Self::Go,
        Self::Anatomy,
        Self::Development,
        Self::Disease,
        Self::Sequence,
        Self::Misc,
        Self::PsiMi,
        Self::Stock,
        Self::Chebi,
        Self::Fbbi,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Go => "go",
            Self::Anatomy => "anatomy",
            Self::Development => "development",
            Self::Disease => "disease",
            Self::Sequence => "sequence",
            Self::Misc => "misc",
            Self::PsiMi => "psi_mi",
            Self::Stock => "stock",
            Self::Chebi => "chebi",
            Self::Fbbi => "fbbi",
        }
    }
    fn projected(self) -> bool {
        matches!(self, Self::Chebi | Self::Fbbi)
    }
    /// Release vocabulary labels, or the corresponding Chado cv.name values.
    pub fn cv_names(self) -> &'static [&'static str] {
        match self {
            Self::Go => &[
                "biological_process",
                "molecular_function",
                "cellular_component",
            ],
            Self::Anatomy => &["FlyBase anatomy CV"],
            Self::Development => &["FlyBase development CV"],
            Self::Disease => &["disease_ontology"],
            Self::Sequence => &["SO"],
            Self::Misc => &["FlyBase miscellaneous CV"],
            Self::PsiMi => &["PSI-MI"],
            Self::Chebi => &["Application and Biological Role"],
            Self::Fbbi => &["Imaging Methods"],
            Self::Stock => &[
                "FlyBase_stock_CV",
                "stock_breeding_history",
                "stock_collection",
                "stock_feature",
                "stock_predefined_set",
                "stock_state",
            ],
        }
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchVocabularyParams {
    /// Free text, at least 2 characters; matches term names and synonyms.
    #[serde(default)]
    pub query: String,
    /// Vocabularies to search (default all). Pass list_options=true to see them.
    pub vocabularies: Option<Vec<Vocabulary>>,
    /// Terms to return (default 25, max 100).
    pub limit: Option<u32>,
    /// If true, return only the vocabulary names and nothing else.
    pub list_options: Option<bool>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetTermParams {
    /// A vocabulary term ID: GO:0007219, FBbt:00004729, FBcv:0000013, FBdv:00005289, FBsv:0000002, DOID:1289, SO:0000704, FBbi:00000009, CHEBI:50906.
    pub term_id: String,
    /// Rows to skip. In a term report this pages children 100 at a time and offset + 100 may not exceed 10,000.
    /// In an annotation_view follow the returned next_offset.
    pub offset: Option<u32>,
    /// Optional exact-term data: direct_fields, statements, records, or go_evidence. Omit for the term report.
    annotation_view: Option<AnnotationView>,
    /// Exact annotation_key from direct_fields or statements. Required in the records view.
    annotation_key: Option<String>,
    /// FlyBase class code from a group's record_counts (such as FBgn, FBal, FBig or FBst). Required in the records view.
    record_class: Option<String>,
    /// Page size for annotation_view (default 25, max 100).
    limit: Option<u32>,
    /// Optional exact FBgn primary ID for the go_evidence view.
    gene_id: Option<String>,
    /// Optional exact Chado GO qualifier such as involved_in or enables for the go_evidence view.
    go_qualifier: Option<String>,
    /// Optional NOT filter for go_evidence. Omit to return both positive and negated annotations.
    negated: Option<bool>,
}

#[derive(Serialize)]
struct TermHit {
    id: String,
    name: String,
    vocabulary: String,
    definition: Option<String>,
    synonyms: Option<String>,
    match_kind: String,
    link: String,
}

impl TermHit {
    fn order(&self) -> (u8, usize, &str, &str) {
        let rank = match self.match_kind.as_str() {
            "exact" => 0,
            "prefix" => 1,
            _ => 2,
        };
        (rank, self.name.chars().count(), &self.name, &self.id)
    }
}

fn release_hits(catalog: &ReleaseTerms, selected: &[Vocabulary], query: &str) -> Vec<TermHit> {
    let query = query.to_lowercase();
    catalog
        .terms()
        .filter_map(|(id, term)| {
            let vocab = if id.starts_with("CHEBI:") {
                Vocabulary::Chebi
            } else {
                Vocabulary::Fbbi
            };
            if term.is_obsolete || !selected.contains(&vocab) {
                return None;
            }
            let name = term.name.to_lowercase();
            let kind = if name == query {
                "exact"
            } else if name.starts_with(&query) {
                "prefix"
            } else if name.contains(&query)
                || term
                    .synonyms
                    .iter()
                    .any(|s| s.name.to_lowercase().contains(&query))
            {
                "substring"
            } else {
                return None;
            };
            let synonyms = (!term.synonyms.is_empty()).then(|| {
                term.synonyms
                    .iter()
                    .map(|s| s.name.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            });
            Some(TermHit {
                id: id.to_owned(),
                name: term.name.clone(),
                vocabulary: vocab.cv_names()[0].into(),
                definition: term.definition.clone(),
                synonyms,
                match_kind: kind.into(),
                link: cv_term_link(id),
            })
        })
        .collect()
}

#[tool_router(router = tool_router_vocabulary, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "search_vocabulary",
        description = "Search FlyBase controlled vocabularies (GO, anatomy FBbt, development FBdv, disease DOID, sequence SO, miscellaneous FBcv, PSI-MI, stock FBsv, and release-backed ChEBI role and FBbi imaging terms) by term name or synonym. Returns term IDs for get_term. Use when you need the ID of a biological concept rather than a gene or allele."
    )]
    pub async fn search_vocabulary(
        &self,
        Parameters(p): Parameters<SearchVocabularyParams>,
    ) -> Result<CallToolResult, ErrorData> {
        const T: &str = "search_vocabulary";
        let started = std::time::Instant::now();
        let res = async {
            let key = ResponseCache::key(T, &p);
            self.caches
                .response
                .get_or_else(key, async {
                    let _permit = self.limits.light(T).await?;
                    self.search_vocabulary_impl(p).await
                })
                .await
        }
        .await;
        Ok(complete(T, started, res))
    }

    async fn search_vocabulary_impl(
        &self,
        p: SearchVocabularyParams,
    ) -> ToolResult<CallToolResult> {
        const T: &str = "search_vocabulary";
        if p.list_options.unwrap_or(false) {
            let vocabs: Vec<Value> = Vocabulary::ALL
                .iter()
                .filter(|v| !v.projected() || self.release_terms.is_some())
                .map(|v| json!({"name": v.name(), "cv_names": v.cv_names()}))
                .collect();
            return Ok(Envelope::new(T, &self.release)
                .summary("Vocabularies you can pass in `vocabularies`.")
                .field("vocabularies", json!(vocabs))
                .finish());
        }
        let q = p.query.trim().to_string();
        if q.chars().count() < 2 || q.len() > 200 {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "query",
                message: "must be 2 to 200 characters".into(),
            });
        }
        let limit = clamp_limit(p.limit);
        let filter = p.vocabularies.as_deref().filter(|v| !v.is_empty());
        let selected = filter.unwrap_or(Vocabulary::ALL);
        let use_release = selected.iter().any(|v| v.projected());
        if use_release && filter.is_some() && self.release_terms.is_none() {
            return Err(ToolError::BackendUnavailable {
                tool: T,
                message: format!(
                    "release vocabulary terms are unavailable for {}",
                    self.release
                ),
            });
        }
        let mut terms = Vec::new();
        if q.chars().any(char::is_alphanumeric) {
            if selected.iter().any(|v| !v.projected()) {
                // A missing filter preserves the original unrestricted Chado vocabulary search.
                let cvs: Option<Vec<&str>> = filter.map(|v| {
                    v.iter()
                        .filter(|v| !v.projected())
                        .flat_map(|v| v.cv_names().iter().copied())
                        .collect()
                });
                let rows = self
                    .chado
                    .query(
                        T,
                        "vocab/search",
                        &[
                            &q,
                            &like_escape(&q),
                            &cvs,
                            &(limit + 1),
                            &self.release_terms.is_some(),
                        ],
                    )
                    .await?;
                terms.extend(rows.iter().map(|r| {
                    let id: String = r.get("term_id");
                    TermHit {
                        link: cv_term_link(&id),
                        id,
                        name: r.get("name"),
                        vocabulary: r.get("vocabulary"),
                        definition: r.get("definition"),
                        synonyms: r.get("synonyms"),
                        match_kind: r.get("match_kind"),
                    }
                }));
            }
            if use_release && let Some(catalog) = &self.release_terms {
                terms.extend(release_hits(catalog, selected, &q));
                terms.sort_by(|a, b| a.order().cmp(&b.order()));
            }
        }
        let has_more = terms.len() > limit as usize;
        terms.truncate(limit as usize);
        let summary = match terms.first() {
            None => format!("No vocabulary terms match '{q}'."),
            Some(t) => format!(
                "{} term(s) for '{q}'{}; first: {} ({}).",
                terms.len(),
                if has_more {
                    ", more available with a narrower query"
                } else {
                    ""
                },
                t.id,
                t.name
            ),
        };
        let mut env = Envelope::new(T, &self.release)
            .summary(summary)
            .field("terms", json!(terms))
            .field("has_more", json!(has_more));
        if let Some(t) = terms.first() {
            env = env.link("first_term", t.link.clone());
        }
        Ok(env.finish())
    }

    #[tool(
        name = "get_term",
        description = "Full report for one vocabulary term ID (GO:..., FBbt:..., FBcv:..., FBdv:..., FBsv:..., DOID:..., SO:..., MI:..., FBbi:..., CHEBI:...): definition, synonyms, parents, children (100 per page; page with offset), and annotation counts by data class for Chado vocabularies. When release ontology history is available, exact primary IDs in the published OBO take precedence over alternate IDs. A uniquely owned alternate ID resolves to the primary ID with resolved_from. The ontology_history section lists alternate IDs, obsolete status, explicit replacements and separate terms to consider. The external_references section contains released OBO cross-references, definition and synonym citations, and separate links to term viewers such as QuickGO and the Alliance. Use annotation_view=direct_fields for named exact-term field counts or annotation_view=statements for exact-term groups, including compound or qualified heads. Use annotation_view=records with a returned annotation_key and record_class to list the linked FlyBase reports, including stocks and interaction groups. Use annotation_view=go_evidence for per-annotation GO publications and evidence, with optional gene_id, go_qualifier or negated filters. Follow next_offset to continue. Use search_vocabulary to find term IDs. Use entities_for_term for descendant membership."
    )]
    pub async fn get_term(
        &self,
        Parameters(p): Parameters<GetTermParams>,
    ) -> Result<CallToolResult, ErrorData> {
        const T: &str = "get_term";
        let started = std::time::Instant::now();
        let res = async {
            let key = ResponseCache::key(T, &p);
            self.caches
                .response
                .get_or_else(key, async {
                    let permit = self.limits.light(T).await?;
                    self.get_term_impl(p, permit).await
                })
                .await
        }
        .await;
        Ok(complete(T, started, res))
    }

    /// Chado-backed sections share one connection and a single fetch of the term row.
    async fn get_term_impl(
        &self,
        p: GetTermParams,
        permit: tokio::sync::OwnedSemaphorePermit,
    ) -> ToolResult<CallToolResult> {
        const T: &str = "get_term";
        let input = p.term_id.trim();
        let history = self
            .release_terms
            .as_ref()
            .and_then(|catalog| catalog.ontology_history());
        let id = canonical_term_id(input)
            .or_else(|| {
                history
                    .filter(|h| !h.alternates(input).is_empty())
                    .map(|_| input.to_owned())
            })
            .ok_or_else(|| ToolError::InvalidInput {
                tool: T,
                arg: "term_id",
                message: format!(
                    "'{input}' is not a vocabulary term ID such as GO:0007219 or FBbt:00004729"
                ),
            })?;
        let lookup_id = match history
            .map(|history| history.alternates(&id))
            .unwrap_or_default()
        {
            [] => &id,
            [owner] => owner,
            owners => {
                return Err(ToolError::InvalidInput {
                    tool: T,
                    arg: "term_id",
                    message: format!(
                        "{id} is an alternate ID for multiple terms: {}",
                        owners.join(", ")
                    ),
                });
            }
        };
        if !matches!(p.annotation_view, Some(AnnotationView::GoEvidence))
            && (p.gene_id.is_some() || p.go_qualifier.is_some() || p.negated.is_some())
        {
            return Err(annotations::invalid(
                "annotation_view",
                "gene_id, go_qualifier and negated apply to the go_evidence view",
            ));
        }
        if let Some(view) = p.annotation_view {
            let term = lookup_id.clone();
            let resolved_from = (id != term).then_some(id);
            if matches!(view, AnnotationView::GoEvidence) {
                if p.annotation_key.is_some() || p.record_class.is_some() {
                    return Err(annotations::invalid(
                        "annotation_view",
                        "annotation_key and record_class apply to the records view",
                    ));
                }
                let _permit = permit;
                return go_evidence::view(self, p, term, resolved_from).await;
            }
            return annotations::view(self, p, term, resolved_from, view, permit).await;
        }
        let _permit = permit;
        if p.annotation_key.is_some() || p.record_class.is_some() || p.limit.is_some() {
            return Err(annotations::invalid(
                "annotation_view",
                "annotation_key, record_class and limit require an annotation_view",
            ));
        }
        let offset = i64::from(p.offset.unwrap_or(0));
        if offset + 100 > MAX_OFFSET {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "offset",
                message: format!("offset + 100 may not exceed {MAX_OFFSET}"),
            });
        }
        let ctx = self
            .report_context(T, lookup_id.clone(), 100, offset)
            .await?;
        let rt = CvTerm::for_id(&ctx.id);
        let names: Vec<&str> = rt
            .default_sections()
            .iter()
            .chain(rt.optional_sections())
            .copied()
            .collect();
        let results = futures::future::join_all(names.iter().map(|n| rt.section(&ctx, n))).await;
        // Same policy as get_report: NotFound (the term does not exist) aborts; any other section failure becomes an
        // error object so a slow annotation_counts cannot sink the definition.
        let mut sections = Map::new();
        let mut section_errors: Vec<String> = Vec::new();
        for (name, res) in names.iter().zip(results) {
            match res {
                Ok(v) => {
                    sections.insert(name.to_string(), v);
                }
                Err(e @ ToolError::NotFound { .. }) | Err(e @ ToolError::InvalidInput { .. }) => {
                    return Err(e);
                }
                Err(e) => {
                    tracing::warn!(tool = T, id = %id, section = name, error = %e, "section failed");
                    sections.insert(name.to_string(), section_error(&e));
                    section_errors.push(name.to_string());
                }
            }
        }
        if let Some((history_index, (history, file))) =
            history.and_then(|index| index.get(&ctx.id).map(|term| (index, term)))
        {
            let source_url = format!(
                "https://s3ftp.flybase.org/releases/{}/precomputed_files/ontologies/{file}",
                self.release,
            );
            let mut metadata =
                serde_json::to_value(history).expect("serializable ontology history");
            if let Some(references) = history_index.external_references(&ctx.id, &source_url) {
                sections.insert("external_references".into(), references);
            }
            metadata["source_url"] = json!(source_url);
            sections.insert("ontology_history".into(), metadata);
        }
        let label = sections["definition"]["name"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let failed = if section_errors.is_empty() {
            String::new()
        } else {
            format!(" Failed sections: {}.", section_errors.join(", "))
        };
        let mut env = Envelope::new(T, &self.release)
            .summary(format!(
                "{} ({label}): {}.{failed}",
                ctx.id,
                names
                    .join(", ")
                    .replace("annotation_counts", "annotation counts"),
            ))
            .link("report", cv_term_link(&ctx.id))
            .field("id", json!(ctx.id))
            .field("type", json!("cv_term"))
            .field("offset", json!(offset))
            .field("sections", Value::Object(sections));
        if !section_errors.is_empty() {
            env = env.field("section_errors", json!(section_errors));
        }
        if id != ctx.id {
            env = env.field("resolved_from", json!(id));
        }
        Ok(env.finish())
    }
}
