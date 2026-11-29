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
    /// One gene symbol or identifier accepted by the selected FlyBase Homologs input species.
    query: String,
    /// Species in which to look up the input gene.
    input_species: Species,
    /// Distinct target species to search. Omit to use the website's default species selection.
    output_species: Option<Vec<Species>>,
    /// Exclude DIOPT scores below 3 using the website's weak-score control.
    exclude_weak: Option<bool>,
    /// Number of result rows to skip. Resend the same search settings to continue.
    offset: Option<u32>,
    /// Maximum rows on this page. Defaults to 25 and accepts up to 100.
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
            exclude_weak: params.exclude_weak.unwrap_or(false),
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
        description = "Search the FlyBase Homologs tab by gene symbol or identifier in one of its twelve input species. Select output species and optionally exclude DIOPT scores below 3. Returns paged pair rows in website order with scores, best-match flags, algorithm sources, report links, reverse searches, alignments, transgene links and a native TSV download link."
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
            let mut bytes = 0;
            let mut matches = Vec::new();
            for pair in results.matches.iter().skip(offset).take(limit) {
                bytes += pair.len() + 1;
                if bytes > PAGE_BYTES {
                    break;
                }
                matches.push(serde_json::from_str::<Value>(pair).map_err(|_| unavailable())?);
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
