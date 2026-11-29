use super::{Envelope, TOOL, ToolError, ToolResult, clamp_limit, invalid, paged};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

const TARGET_CODE_BYTES: usize = 4;
const MAX_TEMPLATE_ID_BYTES: usize = 32;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum TemplateRequest {
    /// Browse templates. Matches all supplied keywords in the selected target.
    List {
        /// Website target code, e.g. fbgn (Genes, the default) or fbst (Stocks).
        #[schemars(length(min = TARGET_CODE_BYTES, max = TARGET_CODE_BYTES))]
        target: Option<String>,
        /// Case-sensitive keyword values from all_keywords. Spaces may replace underscores.
        #[serde(default)]
        #[schemars(length(max = 32))]
        keywords: Vec<String>,
    },
    /// Retrieve one original QueryBuilder template by the id returned from list.
    Get {
        #[schemars(length(max = MAX_TEMPLATE_ID_BYTES))]
        id: String,
    },
}

#[derive(Deserialize)]
struct Catalog {
    release: String,
    templates: BTreeMap<String, Template>,
}

#[derive(Deserialize)]
struct Template {
    target: String,
    description: String,
    keywords: Vec<String>,
    query_text: String,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../data/query_templates.json"))
        .expect("valid bundled QueryBuilder template catalog")
});

const TARGETS: [(&str, &str); 13] = [
    ("fbab", "Aberrations"),
    ("fbal", "Alleles"),
    ("fbba", "Balancers"),
    ("fbcl", "Clones"),
    ("fbgn", "Genes"),
    ("fbti", "Insertions"),
    ("fbte", "Natural Transposons"),
    ("fbpp", "Polypeptides"),
    ("fbtp", "Recombinant Constructs"),
    ("fbrf", "References"),
    ("fbsf", "Sequence Features"),
    ("fbst", "Stocks"),
    ("fbtr", "Transcripts"),
];

impl TemplateRequest {
    pub(super) fn respond(
        self,
        release: &str,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> ToolResult<CallToolResult> {
        if CATALOG.release != release {
            return Err(ToolError::BackendUnavailable {
                tool: TOOL,
                message: "no QueryBuilder template catalog for this release".into(),
            });
        }
        let envelope = Envelope::new(TOOL, release);
        match self {
            Self::Get { id } => {
                if limit.is_some() || offset.is_some() {
                    return Err(invalid("templates", "paging applies to template lists"));
                }
                if id.len() > MAX_TEMPLATE_ID_BYTES {
                    return Err(invalid(
                        "templates.id",
                        "choose a template id returned by list",
                    ));
                }
                let item = CATALOG.templates.get(&id).ok_or_else(|| {
                    invalid("templates.id", "choose a template id returned by list")
                })?;
                Ok(envelope
                    .summary("Original FlyBase QueryBuilder template.")
                    .field("id", json!(id))
                    .field("target", json!(item.target))
                    .field("description", json!(item.description))
                    .field("keywords", json!(item.keywords))
                    .field("query_text", json!(item.query_text))
                    .finish())
            }
            Self::List { target, keywords } => {
                let target = target.as_deref().unwrap_or("fbgn");
                if target.len() != TARGET_CODE_BYTES || !target.is_ascii() {
                    return Err(invalid("templates.target", "choose a listed target code"));
                }
                let target = target.to_ascii_lowercase();
                if !TARGETS.iter().any(|(code, _)| *code == target) {
                    return Err(invalid("templates.target", "choose a listed target code"));
                }
                if keywords.len() > 32
                    || keywords
                        .iter()
                        .any(|k| k.len() > 128 || k.trim().is_empty())
                {
                    return Err(invalid(
                        "templates.keywords",
                        "supply up to 32 nonempty keyword values of at most 128 bytes each",
                    ));
                }
                let filters: Vec<_> = keywords
                    .iter()
                    .map(|k| k.split_ascii_whitespace().collect::<Vec<_>>().join("_"))
                    .collect();
                let mut all = BTreeSet::new();
                let mut available = BTreeSet::new();
                let mut matches = Vec::new();
                for (id, item) in CATALOG.templates.iter().filter(|(_, t)| t.target == target) {
                    all.extend(&item.keywords);
                    if filters.iter().all(|k| item.keywords.contains(k)) {
                        available.extend(&item.keywords);
                        matches.push(json!({"id": id, "description": item.description, "keywords": item.keywords}));
                    }
                }
                let limit = clamp_limit(limit);
                let offset = i64::from(offset.unwrap_or_default());
                let total = matches.len() as i64;
                let page: Vec<_> = matches
                    .into_iter()
                    .skip(offset as usize)
                    .take(limit as usize)
                    .collect();
                let length = page.len();
                let targets: Vec<_> = TARGETS
                    .iter()
                    .map(|(id, label)| json!({"code": id, "label": label}))
                    .collect();
                Ok(paged(
                    envelope
                        .summary("FlyBase QueryBuilder templates matching the target and keywords.")
                        .field("target", json!(target))
                        .field("targets", json!(targets))
                        .field("all_keywords", json!(all))
                        .field("available_keywords", json!(available))
                        .field("templates", json!(page))
                        .field("limit", json!(limit))
                        .field("offset", json!(offset)),
                    total,
                    offset,
                    length,
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CATALOG, MAX_TEMPLATE_ID_BYTES, TARGETS};

    #[test]
    fn each_bundled_template_has_a_browsable_target() {
        for (id, template) in &CATALOG.templates {
            assert!(
                id.len() <= MAX_TEMPLATE_ID_BYTES
                    && TARGETS.iter().any(|(code, _)| *code == template.target),
                "{id} is too long or its target {} is absent from the template menu",
                template.target
            );
        }
    }
}
