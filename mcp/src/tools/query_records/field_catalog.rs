use super::{
    Envelope, QueryRecords, RecordClass, TOOL, ToolError, ToolResult, clamp_limit, invalid, paged,
    selector_metadata,
};
use crate::backends::{
    query_field_autocomplete::QueryFieldAutocomplete,
    query_field_values::{FIELD_CATALOG_JSON, QueryFieldValues},
};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::LazyLock;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldCatalogRequest {
    /// Optional website dataset code, e.g. fbgn (genes), fbrf (references) or gbrowse.
    pub dataset: Option<String>,
    /// Case-insensitive substring of a website field ID or displayed field name.
    #[schemars(length(max = 128))]
    pub text: Option<String>,
}

#[derive(Deserialize)]
struct Catalog {
    release: String,
    datasets: Vec<Dataset>,
}

#[derive(Deserialize)]
struct Dataset {
    dataset: String,
    default: Option<String>,
    fields: Vec<WebsiteField>,
}

#[derive(Deserialize)]
struct WebsiteField {
    field: Option<String>,
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(FIELD_CATALOG_JSON).expect("valid bundled QueryBuilder field catalog")
});

impl FieldCatalogRequest {
    pub(super) fn respond(
        self,
        release: &str,
        backend: Option<&QueryRecords>,
        popups: Option<&QueryFieldValues>,
        autocomplete: Option<&QueryFieldAutocomplete>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> ToolResult<CallToolResult> {
        if release != CATALOG.release {
            return Err(ToolError::BackendUnavailable {
                tool: TOOL,
                message: "no QueryBuilder field catalog for this release".into(),
            });
        }
        let dataset = self.dataset.as_deref().map(str::trim);
        if let Some(code) = dataset
            && !CATALOG
                .datasets
                .iter()
                .any(|d| d.dataset.eq_ignore_ascii_case(code))
        {
            return Err(invalid(
                "field_catalog.dataset",
                "choose a website dataset from datasets",
            ));
        }
        let text = self.text.as_deref().unwrap_or("");
        if text.chars().count() > 128 {
            return Err(invalid("field_catalog.text", "use up to 128 characters"));
        }
        let text = text.trim().to_lowercase();
        let limit = clamp_limit(limit) as usize;
        let offset = offset.unwrap_or(0) as usize;
        let mut total = 0;
        let mut rows = Vec::new();
        for source in &CATALOG.datasets {
            if dataset.is_some_and(|code| !source.dataset.eq_ignore_ascii_case(code)) {
                continue;
            }
            let class = RecordClass::from_website_target(&source.dataset);
            for entry in &source.fields {
                if !text.is_empty()
                    && ![entry.field.as_deref(), entry.name.as_deref()]
                        .into_iter()
                        .flatten()
                        .any(|value| value.to_lowercase().contains(&text))
                {
                    continue;
                }
                total += 1;
                if total <= offset || rows.len() == limit {
                    continue;
                }
                let selectors =
                    backend.map(|index| typed_selectors(index, class, entry.field.as_deref()));
                let mut row = json!({
                    "dataset": source.dataset,
                    "website_field": entry.field,
                    "name": entry.name,
                    "website_type": entry.kind,
                    "session_scoped": source.dataset == "upload",
                    "data_class": class,
                    "query_records_selectors": selectors,
                });
                if let Some(store) = popups {
                    row["popup_values_available"] = json!(
                        entry
                            .field
                            .as_deref()
                            .is_some_and(|field| store.menu(&source.dataset, field).is_some())
                    );
                }
                if let Some(store) = autocomplete {
                    row["autocomplete_available"] = json!(
                        entry
                            .field
                            .as_deref()
                            .is_some_and(|field| store.supports(field))
                    );
                }
                rows.push(row);
            }
        }
        let datasets: Vec<_> = CATALOG.datasets.iter().map(|d| json!({
            "dataset": d.dataset, "website_default": d.default, "field_count": d.fields.len()
        })).collect();
        let envelope = Envelope::new(TOOL, release)
            .summary(format!("{total} matching website QueryBuilder fields."))
            .field("datasets", json!(datasets))
            .field("query_index_available", json!(backend.is_some()))
            .field("fields", json!(rows));
        Ok(paged(envelope, total as i64, offset as i64, rows.len()))
    }
}

pub(super) fn website_field_dataset(
    release: &str,
    dataset: &str,
    field: &str,
    dataset_arg: &'static str,
    field_arg: &'static str,
) -> ToolResult<&'static str> {
    if release != CATALOG.release {
        return Err(ToolError::BackendUnavailable {
            tool: TOOL,
            message: "no QueryBuilder field catalog for this release".into(),
        });
    }
    let source = CATALOG
        .datasets
        .iter()
        .find(|entry| entry.dataset.eq_ignore_ascii_case(dataset))
        .ok_or_else(|| invalid(dataset_arg, "choose a website dataset from field_catalog"))?;
    if !source
        .fields
        .iter()
        .any(|entry| entry.field.as_deref() == Some(field))
    {
        return Err(invalid(
            field_arg,
            "choose a qualified website_field for this dataset from field_catalog",
        ));
    }
    Ok(&source.dataset)
}

fn typed_selectors(
    index: &QueryRecords,
    source_class: Option<RecordClass>,
    website_id: Option<&str>,
) -> Vec<serde_json::Value> {
    let Some(id) = website_id else {
        return Vec::new();
    };
    // Ordinary record fields store their unqualified native name. A specialized
    // editor field such as go-id can produce records of another data class.
    let name = if source_class.is_some() {
        id.split_once('-').map_or(id, |(_, name)| name)
    } else {
        id
    };
    let mut selectors = Vec::new();
    for class in RecordClass::ALL {
        if source_class.is_some_and(|native| native != class) {
            continue;
        }
        for field in index
            .fields(class)
            .iter()
            .filter(|field| field.website_field == name)
        {
            let mut metadata = selector_metadata(index, class, field);
            metadata["data_class"] = json!(class);
            selectors.push(metadata);
        }
    }
    selectors
}
