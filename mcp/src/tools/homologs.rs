//! Release-checked DIOPT search through the FlyBase Homologs form.
mod website;

use crate::{
    error::{ToolError, ToolResult},
    limits::{MAX_JSON_BYTES, clamp_limit},
    output::{Envelope, complete},
    server::FlyBaseServer,
};
use moka::future::Cache;
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

const TOOL: &str = "search_homologs";
const PAGE_BYTES: usize = MAX_JSON_BYTES / 2;
const MAX_ROWS: usize = 10_000;
const MAX_ROW_BYTES: usize = 8192;
const MAX_RESULT_BYTES: usize = 8 * 1024 * 1024;

macro_rules! homolog_species {
    ($($code:ident => $label:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, Eq, PartialEq, Hash)]
        enum Species {
            $($code),+
        }

        impl Species {
            const ALL: &'static [Self] = &[$(Self::$code),+];

            fn code(self) -> &'static str {
                match self { $(Self::$code => stringify!($code)),+ }
            }

            fn from_label(label: &str) -> Option<Self> {
                match label { $($label => Some(Self::$code)),+, _ => None }
            }

            fn from_code(code: &str) -> Option<Self> {
                match code { $(stringify!($code) => Some(Self::$code)),+, _ => None }
            }
        }
    };
}

homolog_species! {
    Hsap => "Homo sapiens",
    Rnor => "Rattus norvegicus",
    Mmus => "Mus musculus",
    Xtro => "Xenopus tropicalis",
    Drer => "Danio rerio",
    Dmel => "Drosophila melanogaster",
    Agam => "Anopheles gambiae",
    Cele => "Caenorhabditis elegans",
    Atha => "Arabidopsis thaliana",
    Scer => "Saccharomyces cerevisiae",
    Spom => "Schizosaccharomyces pombe",
    Ecol => "Escherichia coli",
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HomologParams {
    /// Gene symbol or identifier in `input_species`.
    query: String,
    /// Input gene species.
    input_species: Species,
    /// Target species (omit for website defaults).
    output_species: Option<Vec<Species>>,
    /// Exclude DIOPT scores below 3 (default true).
    exclude_weak: Option<bool>,
    /// Include DIOPT algorithm names per row (default false).
    include_methods: Option<bool>,
    /// Include external alignment/reverse/report URLs per row (default false).
    include_links: Option<bool>,
    /// Rows to skip (resend same settings to continue).
    offset: Option<u32>,
    /// Max rows per page (default 25, max 100).
    limit: Option<u32>,
}

#[derive(Clone, Eq, PartialEq, Hash)]
struct HomologForm {
    query: String,
    input_species: Species,
    output_species: Vec<Species>,
    exclude_weak: bool,
}

impl HomologForm {
    fn new(params: &HomologParams) -> ToolResult<Self> {
        let query = params.query.trim();
        if query.is_empty()
            || query == "0"
            || query.len() > 100
            || query.chars().any(char::is_whitespace)
            || params.query.chars().any(char::is_control)
        {
            return Err(invalid(
                "query",
                "enter one gene symbol or identifier up to 100 bytes",
            ));
        }
        let output_species = match params.output_species.as_deref() {
            None => Vec::new(),
            Some(requested) if valid_targets(requested) => requested.to_vec(),
            Some(_) => {
                return Err(invalid(
                    "output_species",
                    "select one to twelve distinct target species or omit the field",
                ));
            }
        };
        Ok(Self {
            query: query.into(),
            input_species: params.input_species,
            output_species,
            exclude_weak: params.exclude_weak.unwrap_or(true),
        })
    }

    fn fields(&self) -> Vec<(&str, &str)> {
        let mut fields = vec![
            ("mode", "diopt"),
            ("homolog", self.query.as_str()),
            ("homologinput", self.input_species.code()),
        ];
        fields.extend(
            self.output_species
                .iter()
                .map(|value| ("homologoutput", value.code())),
        );
        if self.exclude_weak {
            fields.push(("filterweak", "1"));
        }
        fields
    }
}

fn valid_targets(species: &[Species]) -> bool {
    (1..=Species::ALL.len()).contains(&species.len())
        && species
            .iter()
            .enumerate()
            .all(|(i, target)| !species[..i].contains(target))
}

#[derive(Serialize)]
struct QueryGene {
    species: Species,
    symbol: String,
    by_synonym: bool,
    gene_reports: Vec<String>,
}

struct HomologResults {
    version: Option<String>,
    output_species: Vec<Species>,
    matches: Vec<Box<str>>,
    weight: u32,
}

type HomologCache = Cache<(String, HomologForm), Arc<HomologResults>>;
static CACHE: LazyLock<HomologCache> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(24 * 1024 * 1024)
        .weigher(|_: &(String, HomologForm), rows: &Arc<HomologResults>| rows.weight)
        .time_to_live(Duration::from_secs(120))
        .build()
});

#[tool_router(router = tool_router_homologs, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "search_homologs",
        description = "Search FlyBase DIOPT Homologs across 12 species (default exclude_weak=true). Returns scores, max_score fractions, and best-match flags; pass include_methods=true or include_links=true for algorithm lists and external alignment URLs."
    )]
    pub async fn search_homologs(
        &self,
        Parameters(params): Parameters<HomologParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let started = Instant::now();
        let outcome = async {
            let form = HomologForm::new(&params)?;
            let offset = params.offset.unwrap_or_default() as usize;
            let key = (self.release.clone(), form.clone());
            let results = if offset == 0 {
                CACHE
                    .try_get_with(key, async {
                        let _permit = self.limits.website(TOOL).await?;
                        website::fetch(&self.release, &form).await.map(Arc::new)
                    })
                    .await
                    .map_err(|error| (*error).clone())?
            } else {
                CACHE.get(&key).await.ok_or_else(|| {
                    invalid(
                        "offset",
                        "this Homologs result is no longer cached; restart at offset 0",
                    )
                })?
            };
            let limit = clamp_limit(params.limit) as usize;
            let include_methods = params.include_methods.unwrap_or(false);
            let include_links = params.include_links.unwrap_or(false);
            let mut bytes = 0;
            let mut matches = Vec::new();
            let mut shared_query_gene: Option<Value> = None;
            let mut all_same_query = true;
            for pair in results.matches.iter().skip(offset).take(limit) {
                let mut row = serde_json::from_str::<Value>(pair).map_err(|_| unavailable())?;
                if let Some(obj) = row.as_object_mut() {
                    if !include_methods {
                        obj.remove("methods");
                    }
                    if !include_links {
                        obj.remove("alignment");
                        obj.remove("reverse_search");
                        obj.remove("transgene_in_fly");
                        obj.remove("gene_reports");
                        if let Some(target) =
                            obj.get_mut("target_gene").and_then(Value::as_object_mut)
                        {
                            target.remove("gene_reports");
                        }
                        if let Some(qg) = obj.get_mut("query_gene").and_then(Value::as_object_mut) {
                            qg.remove("gene_reports");
                        }
                    }
                    if let Some(qg) = obj.get("query_gene") {
                        match &shared_query_gene {
                            None => shared_query_gene = Some(qg.clone()),
                            Some(prev) if prev != qg => all_same_query = false,
                            _ => {}
                        }
                    }
                }
                let row_len = row.to_string().len() + 1;
                bytes += row_len;
                if bytes > PAGE_BYTES {
                    break;
                }
                matches.push(row);
            }
            if all_same_query && shared_query_gene.is_some() {
                for row in &mut matches {
                    if let Some(obj) = row.as_object_mut() {
                        obj.remove("query_gene");
                    }
                }
            }
            let total = results.matches.len();
            let end = offset + matches.len();
            let mut envelope = Envelope::new(TOOL, &self.release)
                .summary(format!("{total} Homologs result rows."))
                .field("query", json!(form.query))
                .field("input_species", json!(form.input_species))
                .field("output_species", json!(results.output_species))
                .field("exclude_weak", json!(form.exclude_weak))
                .field("diopt_version", json!(results.version))
                .field("total", json!(total))
                .field("offset", json!(offset))
                .field("next_offset", json!((end < total).then_some(end)))
                .field("matches", json!(matches));
            if all_same_query && let Some(qg) = shared_query_gene {
                envelope = envelope.field("query_gene", qg);
            }
            if let Some(url) = website::tsv_link(&form, &results.output_species) {
                envelope = envelope.link("native_tsv", url);
            }
            Ok(envelope.finish())
        }
        .await;
        Ok(complete(TOOL, started, outcome))
    }
}

fn invalid(arg: &'static str, message: &'static str) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
}

fn unavailable() -> ToolError {
    crate::backends::website::unavailable(TOOL, "unrecognized FlyBase Homologs results")
}

fn limit_error() -> ToolError {
    ToolError::LimitExceeded {
        tool: TOOL,
        message: "FlyBase Homologs returned too much data; select fewer species".into(),
    }
}
