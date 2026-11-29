mod field_autocomplete;
mod field_catalog;
mod field_values;
mod projected_query;
mod saved_query;
mod templates;

use self::templates::TemplateRequest;
use crate::{
    backends::query_records::{
        Clause, Field, MAX_CLAUSES, MAX_WITHIN_IDS, QueryRecords, RecordClass, SpeciesScope, TOOL,
        WEBSITE_SPECIES, invalid, uses_expression,
    },
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, complete},
    server::FlyBaseServer,
};
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QueryRecordsParams {
    /// Browse original QueryBuilder field names and types and see which typed MCP selectors can search them. Use by itself with optional paging.
    pub field_catalog: Option<field_catalog::FieldCatalogRequest>,
    /// Browse the original popup values for a website dataset and field. Use by itself with optional paging.
    pub field_values: Option<field_values::FieldValuesRequest>,
    /// Suggest ordinary original QueryBuilder field values from typed text. Use by itself with optional paging.
    pub field_autocomplete: Option<field_autocomplete::FieldAutocompleteRequest>,
    /// Search ordinary gene or allele segments and combine their projected target IDs. Use alone with optional paging.
    pub projected_query: Option<projected_query::ProjectedQuery>,
    /// Open, edit, start or run a portable website query file. Run also accepts paging and within_ids.
    pub saved_query: Option<saved_query::SavedQuery>,
    /// Browse original website QueryBuilder templates by target and keyword, or retrieve one by ID. Use by itself with optional paging on lists.
    pub templates: Option<TemplateRequest>,
    /// The single input and output record class.
    pub data_class: Option<RecordClass>,
    /// One to eight field predicates. Specify join on every clause after the first. Omit to return only selected records when within_ids is provided.
    #[schemars(length(min = 1, max = 8))]
    pub clauses: Option<Vec<Clause>>,
    /// Restrict the complete query to these selected FlyBase IDs of the requested class. Duplicates count once and absent IDs do not match.
    #[schemars(length(min = 1, max = 10000))]
    pub within_ids: Option<Vec<String>>,
    /// Species for typed record searches. Defaults to all with within_ids and Dmel otherwise. Expression predicates use the website species membership shown in expression_species. A saved query uses its file species, defaulting to Dmel even with within_ids. For stock, library or construct organism searches, use all with the named species_abbreviation field.
    pub species: Option<String>,
    /// Browse the website's dictionary for this field. Use with data_class and optional paging.
    pub dictionary: Option<String>,
    /// Return supported fields, comparisons, dictionary availability and species.
    pub list_options: Option<bool>,
    /// Page size. Defaults to 25 and is capped at 100.
    pub limit: Option<u32>,
    /// Zero-based page offset. For matching records and dictionaries.
    pub offset: Option<u32>,
}

#[tool_router(router = tool_router_query_records, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "query_records",
        description = "Query FlyBase genes, alleles, insertions, transcripts, polypeptides, aberrations, balancers, natural transposons, sequence features, references, stocks, clones, libraries and constructs by named fields from website QueryBuilder. The construct class includes FBtp constructs, FBmc plasmids and FBms molecular segments. Available fields include IDs, symbols, aliases, curated text, linked records and numeric properties such as sequence length or publication year, DOIs, PubMed IDs, stock numbers, clone accessions and library links. Combine up to eight predicates left to right using and, or and but_not. Pass within_ids to return or refine a selected list of FlyBase IDs. Returns an exact total and FlyBase IDs ordered for paging and batch_download. When the GO catalog is available, use the gene go_term field with ontology_term and an exact GO accession. You can include native descendants or request only the term. When the expression catalog is available, use expression_context with expression_matches to match stage, anatomy, subcellular location, qualifiers and assay accessions on one statement. Use the gbrowse_exon_count field, when listed, to filter D. melanogaster genes by published GBrowse exon counts. This field requires Dmel species scope, including with within_ids. Use list_options=true for the supported fields and operators by data class, or select a field dictionary to browse website values. Use field_catalog to browse original website fields, including fields without an indexed selector. Use field_values to browse original website popup choices by dataset and qualified website field, including fields without a typed predicate. Use field_autocomplete with a website dataset, qualified field and typed context to get suggestions from the ordinary editor. Use field_catalog to check autocomplete availability. Use projected_query to search ordinary gene and allele segments, project each to gene, allele or reference IDs, then combine those IDs. Use templates to browse or retrieve original website query templates, or saved_query to open and save a portable website query file. Use saved_query action run for a supported single-class file."
    )]
    pub async fn query_records(
        &self,
        Parameters(p): Parameters<QueryRecordsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = std::time::Instant::now();
        Ok(complete(TOOL, started, self.query_records_impl(p).await))
    }

    async fn query_records_impl(&self, mut p: QueryRecordsParams) -> ToolResult<CallToolResult> {
        let has_field_args = p.data_class.is_some()
            || p.clauses.is_some()
            || p.species.is_some()
            || p.dictionary.is_some()
            || p.list_options.is_some();
        if let Some(request) = p.projected_query {
            if has_field_args
                || p.within_ids.is_some()
                || p.field_catalog.is_some()
                || p.field_values.is_some()
                || p.field_autocomplete.is_some()
                || p.saved_query.is_some()
                || p.templates.is_some()
            {
                return Err(invalid("projected_query", "use alone with optional paging"));
            }
            return request.respond(self, p.limit, p.offset).await;
        }
        if let Some(request) = p.field_autocomplete {
            if has_field_args
                || p.within_ids.is_some()
                || p.field_catalog.is_some()
                || p.field_values.is_some()
                || p.saved_query.is_some()
                || p.templates.is_some()
            {
                return Err(invalid(
                    "field_autocomplete",
                    "use alone with optional paging",
                ));
            }
            return request.respond(self, p.limit, p.offset).await;
        }
        if let Some(request) = p.field_values {
            if has_field_args
                || p.within_ids.is_some()
                || p.field_catalog.is_some()
                || p.saved_query.is_some()
                || p.templates.is_some()
            {
                return Err(invalid("field_values", "use alone with optional paging"));
            }
            return request.respond(self, p.limit, p.offset).await;
        }
        if let Some(request) = p.field_catalog {
            if has_field_args
                || p.within_ids.is_some()
                || p.saved_query.is_some()
                || p.templates.is_some()
            {
                return Err(invalid("field_catalog", "use alone with optional paging"));
            }
            return request.respond(
                &self.release,
                self.query_records.as_deref(),
                self.query_field_values.as_deref(),
                self.query_field_autocomplete.as_deref(),
                p.limit,
                p.offset,
            );
        }
        let mut saved_text = None;
        if let Some(request) = p.saved_query.take() {
            let is_run = matches!(request, saved_query::SavedQuery::Run { .. });
            if has_field_args
                || p.templates.is_some()
                || (!is_run && (p.within_ids.is_some() || p.limit.is_some() || p.offset.is_some()))
            {
                return Err(invalid(
                    "saved_query",
                    "use alone; run accepts paging and within_ids",
                ));
            }
            match request.respond(&self.release)? {
                saved_query::RequestResult::File(file) => return Ok(file),
                saved_query::RequestResult::Execute(text) => saved_text = Some(text),
            }
        }
        if let Some(request) = p.templates {
            if has_field_args || p.within_ids.is_some() {
                return Err(invalid(
                    "templates",
                    "use alone with optional paging on lists",
                ));
            }
            return request.respond(&self.release, p.limit, p.offset);
        }
        let backend = self
            .query_records
            .as_ref()
            .ok_or_else(|| ToolError::BackendUnavailable {
                tool: TOOL,
                message: "the release query index is unavailable".into(),
            })?;
        if let Some(text) = saved_text {
            let query = saved_query::run::compile(&text, backend)?;
            p.data_class = Some(query.class);
            p.species = Some(query.species);
            p.clauses = Some(query.clauses);
        }
        let envelope = Envelope::new(TOOL, &self.release);
        if p.list_options.unwrap_or_default() {
            if p.clauses.is_some()
                || p.within_ids.is_some()
                || p.dictionary.is_some()
                || p.species.is_some()
                || p.limit.is_some()
                || p.offset.is_some()
            {
                return Err(invalid("list_options", "use alone or with data_class"));
            }
            let envelope = if self.record_xrefs.is_some()
                && p.data_class
                    .is_none_or(|class| matches!(class, RecordClass::Gene | RecordClass::Allele))
            {
                envelope.field("projected_query", projected_query::options())
            } else {
                envelope
            };
            return Ok(envelope
                .summary("Supported fields and comparisons for named FlyBase record searches.")
                .field("options", query_options(backend, p.data_class))
                .field("max_clauses", json!(MAX_CLAUSES))
                .field("max_within_ids", json!(MAX_WITHIN_IDS))
                .field("default_species", json!("Dmel"))
                .field("default_species_within_ids", json!("all"))
                .finish());
        }

        let class = p
            .data_class
            .ok_or_else(|| invalid("data_class", "choose a record class from list_options"))?;
        let limit = clamp_limit(p.limit);
        let offset = i64::from(p.offset.unwrap_or_default());
        let envelope = envelope
            .field("data_class", json!(class))
            .field("limit", json!(limit))
            .field("offset", json!(offset));
        if let Some(field) = p.dictionary {
            if p.clauses.is_some() || p.within_ids.is_some() || p.species.is_some() {
                return Err(invalid(
                    "dictionary",
                    "use with data_class and optional paging",
                ));
            }
            let metadata = backend.field(class, &field, "dictionary")?;
            let info = backend.dictionary_info(class, &field).ok_or_else(|| {
                invalid(
                    "dictionary",
                    "no website dictionary is available for this class and field",
                )
            })?;
            let _permit = self.limits.light(TOOL).await?;
            let values = backend
                .dictionary_page(class, field.clone(), limit, offset)
                .await?;
            return Ok(paged(
                envelope
                    .summary(format!(
                        "{} published dictionary values for {} {}.",
                        info.available,
                        class.key(),
                        metadata.label
                    ))
                    .field("field", json!(field))
                    .field("predicate_operator", json!(metadata.dictionary_operator()))
                    .field("source_total", json!(info.source_total))
                    .field(
                        "dictionary_is_sampled",
                        json!(info.available < info.source_total),
                    )
                    .field("values", json!(values)),
                info.available,
                offset,
                values.len(),
            ));
        }

        let default_species = if p.within_ids.is_some() {
            "all"
        } else {
            "Dmel"
        };
        let species = p.species.as_deref().unwrap_or(default_species).trim();
        let expression = uses_expression(p.clauses.as_deref());
        let selected = if species.eq_ignore_ascii_case("all") {
            None
        } else {
            Some(
                backend
                    .canonical_species(class, species, expression)
                    .ok_or_else(|| invalid("species", "use a species from list_options, or all"))?,
            )
        };
        let scope = backend.species_scope(class, selected.unwrap_or("all"), expression);
        let query = backend.compile(
            class,
            selected,
            p.clauses.as_deref(),
            p.within_ids.as_deref(),
        )?;
        let _permit = self.limits.heavy(TOOL).await?;
        let (total, ids) = backend.records_page(query, limit, offset).await?;
        let summary = match scope {
            SpeciesScope::NoClassMembers => format!(
                "The release species filter has no {} records for {}. For organism searches, use all and the species_abbreviation field.",
                class.key(),
                selected.unwrap_or_default()
            ),
            SpeciesScope::NoReleaseIndex => format!(
                "The website offers {}, and this release has no corresponding species index. Use all for an unfiltered search.",
                selected.unwrap_or_default()
            ),
            SpeciesScope::ConstructExempt => format!(
                "{total} matching construct records. The website's species filter exempts this class. Use the species_abbreviation field for reported organisms."
            ),
            _ => format!("{total} matching {} records.", class.key()),
        };
        Ok(paged(
            envelope
                .summary(summary)
                .field("species", json!(selected.unwrap_or("all")))
                .field("species_scope", json!(scope))
                .field("ids", json!(ids)),
            total,
            offset,
            ids.len(),
        ))
    }
}

fn paged(envelope: Envelope, total: i64, offset: i64, length: usize) -> CallToolResult {
    let returned = length as i64;
    let next = offset + returned;
    let has_more = next < total;
    envelope
        .field("total", json!(total))
        .field("returned", json!(returned))
        .field("has_more", json!(has_more))
        .field("next_offset", json!(has_more.then_some(next)))
        .finish()
}

fn selector_metadata(backend: &QueryRecords, class: RecordClass, field: &Field) -> Value {
    json!({
        "field": field.key,
        "website_field": field.website_field,
        "label": field.label,
        "kind": field.kind(),
        "operators": field.operators(),
        "dictionary": backend.dictionary_info(class, field.key).is_some(),
        "dictionary_operator": field.dictionary_operator(),
    })
}

fn query_options(backend: &QueryRecords, selected: Option<RecordClass>) -> Value {
    let options = RecordClass::ALL
        .into_iter()
        .filter(|class| selected.is_none_or(|value| value == *class))
        .map(|class| {
            let fields: Vec<_> = backend
                .fields(class)
                .iter()
                .map(|field| selector_metadata(backend, class, field))
                .collect();
            let mut species = Vec::new();
            if class.uses_website_species_choices() {
                species.push("all");
            }
            species.extend(backend.species(class).iter().map(String::as_str));
            let species_scope = species
                .iter()
                .filter_map(|name| match backend.species_scope(class, name, false) {
                    SpeciesScope::ReleaseMembership => None,
                    scope => Some((name, scope)),
                })
                .collect::<std::collections::BTreeMap<_, _>>();
            let mut option = json!({
                "data_class": class,
                "fields": fields,
                "species": species,
            });
            if !species_scope.is_empty() {
                option["species_scope"] = json!(species_scope);
            }
            if backend.supports_expression(class) {
                option["expression_species"] = json!(
                    std::iter::once("all")
                        .chain(WEBSITE_SPECIES.lines())
                        .collect::<Vec<_>>()
                );
            }
            option
        })
        .collect::<Vec<_>>();
    json!(options)
}
