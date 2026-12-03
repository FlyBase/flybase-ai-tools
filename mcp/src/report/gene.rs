use super::{
    ReportType, SectionCtx, offset_page, paged, references_section, rows_to_json, strip_markup,
    synonyms_section,
};
use crate::error::{ToolError, ToolResult};
use serde_json::{Map, Value, json};
use std::collections::HashSet;

use crate::backends::{
    curated_expression::CuratedExpression, expression_widgets::ExpressionWidgets,
    quantitative_expression::QuantitativeExpression,
};

#[derive(Clone, Default)]
pub(crate) struct ExpressionSources {
    pub(crate) curated: Option<CuratedExpression>,
    pub(crate) quantitative: Option<QuantitativeExpression>,
    pub(crate) widgets: Option<ExpressionWidgets>,
    pub(crate) bargraphs: Option<crate::backends::bargraphs::Bargraphs>,
}

pub struct Gene;

pub const DEFAULT: &[&str] = &[
    "identity",
    "location",
    "snapshot",
    "go_summary",
    "ortholog_count",
    "phenotype_summary",
    "stock_count",
];
pub const OPTIONAL: &[&str] = &[
    "genetic_toolkit",
    "variant_consequences",
    "protein_domains",
    "alleles",
    "transcripts",
    "go_full",
    "synonyms",
    "references",
    "representative_publications",
    "external_links",
    "expression",
    "flyatlas_classic",
    "knoblich_neural_cells",
    "flycellatlas",
    "mirna_flyatlas2",
    "mirna_lai_development",
    "mirna_lai_tissues",
    "mirna_lai_cell_lines",
    "flyatlas2",
    "modencode_development",
    "modencode_tissues",
    "modencode_cell_lines",
    "modencode_treatments",
    "developmental_proteome",
    "expression_ribbon_anatomy",
    "expression_ribbon_flycellatlas",
    "expression_ribbon_stages",
    "disease_ribbon_all",
    "disease_ribbon_infection",
    "disease_ribbon_anatomical_entity",
    "disease_ribbon_proliferation",
    "disease_ribbon_other",
    "testis_specificity",
];

#[async_trait::async_trait]
impl ReportType for Gene {
    fn name(&self) -> &'static str {
        "gene"
    }
    fn default_sections(&self) -> &'static [&'static str] {
        DEFAULT
    }
    fn optional_sections(&self) -> &'static [&'static str] {
        OPTIONAL
    }
    fn offset_sections(&self) -> &'static [&'static str] {
        &[
            "variant_consequences",
            "genetic_toolkit",
            "protein_domains",
            "references",
            "representative_publications",
            "alleles",
            "expression",
            "flyatlas_classic",
            "knoblich_neural_cells",
            "flycellatlas",
            "mirna_flyatlas2",
            "mirna_lai_development",
            "mirna_lai_tissues",
            "mirna_lai_cell_lines",
            "flyatlas2",
            "modencode_development",
            "modencode_tissues",
            "modencode_cell_lines",
            "modencode_treatments",
            "developmental_proteome",
            "expression_ribbon_anatomy",
            "expression_ribbon_flycellatlas",
            "expression_ribbon_stages",
            "disease_ribbon_all",
            "disease_ribbon_infection",
            "disease_ribbon_anatomical_entity",
            "disease_ribbon_proliferation",
            "disease_ribbon_other",
        ]
    }

    async fn location(&self, ctx: &SectionCtx) -> ToolResult<Option<(String, i64, i64)>> {
        let rows = ctx.query("report/gene/location", &[&ctx.id]).await?;
        // fmin and fmax are nullable: a gene placed on an arm without coordinates has no span.
        Ok(rows.first().and_then(|r| {
            Some((
                r.get::<_, String>("chromosome"),
                i64::from(r.get::<_, Option<i32>>("fmin")?),
                i64::from(r.get::<_, Option<i32>>("fmax")?),
            ))
        }))
    }

    async fn section(&self, ctx: &SectionCtx, name: &str) -> ToolResult<Value> {
        let id = &ctx.id;
        let t = ctx.tool;
        Ok(match name {
            "variant_consequences" => ctx.variant_consequence_page().await?,
            "expression" => {
                let data = ctx.expression.curated.as_ref().ok_or_else(|| {
                    ToolError::BackendUnavailable {
                        tool: t,
                        message: "curated gene expression data is unavailable for this release"
                            .into(),
                    }
                })?;
                data.page(id.clone(), ctx.limit, ctx.offset).await?
            }
            "flyatlas_classic"
            | "knoblich_neural_cells"
            | "flyatlas2"
            | "modencode_development"
            | "modencode_tissues"
            | "modencode_cell_lines"
            | "modencode_treatments" => {
                let data = ctx.expression.quantitative.as_ref().ok_or_else(|| {
                    ToolError::BackendUnavailable {
                        tool: t,
                        message:
                            "quantitative expression profiles are unavailable for this release"
                                .into(),
                    }
                })?;
                data.page(id.clone(), name, ctx.limit, ctx.offset).await?
            }
            "flycellatlas"
            | "mirna_flyatlas2"
            | "mirna_lai_development"
            | "mirna_lai_tissues"
            | "mirna_lai_cell_lines" => {
                let source = ctx.expression.bargraphs.as_ref().ok_or_else(|| ToolError::BackendUnavailable {
                    tool: t, message: "cell-type and microRNA expression data are unavailable for this release".into()
                })?;
                source.page(id.clone(), name, ctx.limit, ctx.offset).await?
            }
            "developmental_proteome"
            | "expression_ribbon_anatomy"
            | "expression_ribbon_flycellatlas"
            | "expression_ribbon_stages"
            | "disease_ribbon_all"
            | "disease_ribbon_infection"
            | "disease_ribbon_anatomical_entity"
            | "disease_ribbon_proliferation"
            | "disease_ribbon_other" => {
                let data = ctx.expression.widgets.as_ref().ok_or_else(|| {
                    ToolError::BackendUnavailable {
                        tool: t,
                        message: "website widget data is unavailable for this release".into(),
                    }
                })?;
                data.section(id.clone(), name, ctx.limit, ctx.offset)
                    .await?
            }
            "testis_specificity" => super::testis_specificity::testis_specificity(ctx).await?,
            "identity" => {
                let r = ctx.query("report/gene/identity", &[id]).await?;
                let r = r.first().ok_or_else(|| ToolError::NotFound {
                    tool: t,
                    message: format!("{id} not found"),
                })?;
                json!({
                    "id": id,
                    "symbol": r.get::<_, Option<String>>("symbol"),
                    "name": r.get::<_, Option<String>>("fullname"),
                    "species": r.get::<_, Option<String>>("species"),
                    "gene_type": r.get::<_, Option<String>>("gene_type").map(|s| strip_markup(&s)),
                    "annotation_id": r.get::<_, Option<String>>("annotation_id"),
                    "cytology": r.get::<_, Option<String>>("cytology").map(|s| s.split(';').next().unwrap_or("").trim().to_string()),
                })
            }
            "location" => {
                let r = ctx.query("report/gene/location", &[id]).await?;
                match r.first() {
                    None => json!({"located": false}),
                    Some(r) => match (
                        r.get::<_, Option<i32>>("fmin"),
                        r.get::<_, Option<i32>>("fmax"),
                    ) {
                        (Some(fmin), Some(fmax)) => json!({
                            "located": true,
                            "chromosome": r.get::<_, String>("chromosome"),
                            "start": fmin + 1,
                            "end": fmax,
                            "strand": r.get::<_, Option<i16>>("strand").unwrap_or(0),
                        }),
                        _ => json!({"located": false}),
                    },
                }
            }
            "snapshot" => {
                let r = ctx.query("report/gene/snapshot", &[id]).await?;
                json!({
                    "text": r.first().and_then(|r| r.get::<_, Option<String>>("value")).map(|s| strip_markup(&s)),
                    "date": r.first().and_then(|r| r.get::<_, Option<String>>("date")),
                })
            }
            "go_summary" | "go_full" => {
                let full = name == "go_full";
                let r = ctx.query("report/gene/go", &[id, &full]).await?;
                let mut by_aspect: Map<String, Value> = Map::new();
                for aspect in [
                    "biological_process",
                    "molecular_function",
                    "cellular_component",
                ] {
                    by_aspect.insert(aspect.into(), json!([]));
                }
                for row in &r {
                    let aspect: String = row.get("aspect");
                    let qualifier: Option<String> = row.get("qualifier");
                    let evidence = if full {
                        row.get::<_, Option<String>>("evidence")
                    } else {
                        let items: Vec<String> = row.get("evidence_items");
                        compact_go_evidence_items(&items)
                    };
                    let mut entry = Map::new();
                    entry.insert(
                        "term_id".into(),
                        json!(format!("GO:{}", row.get::<_, String>("accession"))),
                    );
                    entry.insert("term".into(), json!(row.get::<_, String>("term")));
                    if let Some(ev) = evidence {
                        entry.insert("evidence".into(), json!(ev));
                    }
                    let default_qual = match aspect.as_str() {
                        "biological_process" => Some("involved_in"),
                        "molecular_function" => Some("enables"),
                        "cellular_component" => Some("located_in"),
                        _ => None,
                    };
                    if full {
                        let negated: bool = row.get("is_not");
                        let q_val = if negated {
                            match qualifier {
                                Some(relation) => Some(format!("NOT|{relation}")),
                                None => Some("NOT".to_owned()),
                            }
                        } else {
                            qualifier
                        };
                        entry.insert("qualifier".into(), json!(q_val));
                        entry.insert("negated".into(), json!(negated));
                        entry.insert(
                            "reference_id".into(),
                            json!(row.get::<_, String>("reference_id")),
                        );
                    } else if qualifier.as_deref() != default_qual
                        && let Some(q) = qualifier
                    {
                        entry.insert("qualifier".into(), json!(q));
                    }
                    entry.insert(
                        "is_experimental".into(),
                        json!(row.get::<_, bool>("is_experimental")),
                    );
                    if let Some(Value::Array(a)) = by_aspect.get_mut(&aspect) {
                        a.push(Value::Object(entry));
                    }
                }
                if name == "go_summary" {
                    let sql_capped = r.len() >= 1000;
                    let aspect_cap = if ctx.default_overview {
                        5usize.min(ctx.limit as usize)
                    } else {
                        ctx.limit as usize
                    };
                    let mut totals = Map::new();
                    let mut any_truncated = sql_capped;
                    for (aspect, v) in by_aspect.iter_mut() {
                        if let Value::Array(a) = v {
                            let mut seen = HashSet::new();
                            a.retain(|e| {
                                seen.insert((
                                    e["term_id"].as_str().unwrap_or("").to_string(),
                                    e.get("qualifier")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string(),
                                ))
                            });
                            let full_len = a.len();
                            if full_len > aspect_cap {
                                any_truncated = true;
                                if !sql_capped {
                                    totals.insert(aspect.clone(), json!(full_len));
                                }
                                a.truncate(aspect_cap);
                            }
                        }
                    }
                    if !totals.is_empty() {
                        by_aspect.insert("totals".into(), Value::Object(totals));
                    } else if any_truncated {
                        by_aspect.insert("has_more".into(), json!(true));
                    }
                }
                Value::Object(by_aspect)
            }
            "ortholog_count" => {
                let r = ctx.query("report/gene/ortholog_count", &[id]).await?;
                json!(r.first().map(|r| r.get::<_, i64>("n")).unwrap_or(0))
            }
            "phenotype_summary" => {
                let cap = if ctx.default_overview {
                    10i64.min(ctx.limit)
                } else {
                    ctx.limit
                };
                let fetch = cap + 1;
                let r = ctx
                    .query("report/gene/phenotype_summary", &[id, &fetch])
                    .await?;
                paged(
                    rows_to_json(&r, |r| {
                        let mut obj = Map::new();
                        obj.insert("phenotype".into(), json!(r.get::<_, String>("term")));
                        if let Some(tid) = r.get::<_, Option<String>>("term_id") {
                            obj.insert("term_id".into(), json!(tid));
                        }
                        obj.insert(
                            "allele_count".into(),
                            json!(r.get::<_, i64>("allele_count")),
                        );
                        Value::Object(obj)
                    }),
                    cap,
                )
            }
            "stock_count" => {
                let r = ctx.query("report/gene/stock_count", &[id]).await?;
                json!(r.first().map(|r| r.get::<_, i64>("n")).unwrap_or(0))
            }
            "alleles" => {
                let r = ctx
                    .query("report/gene/alleles", &[id, &ctx.fetch, &ctx.offset])
                    .await?;
                offset_page(
                    rows_to_json(&r, |r| {
                        let mut obj = Map::new();
                        if let Some(aid) = r.get::<_, Option<String>>("fbal_id") {
                            obj.insert("id".into(), json!(aid));
                        }
                        if let Some(sym) = r.get::<_, Option<String>>("symbol") {
                            obj.insert("symbol".into(), json!(strip_markup(&sym)));
                        }
                        if r.get::<_, Option<bool>>("is_construct") == Some(true) {
                            obj.insert("is_construct".into(), json!(true));
                        }
                        if r.get::<_, Option<bool>>("is_alleleof") == Some(true) {
                            obj.insert("is_alleleof".into(), json!(true));
                        }
                        if r.get::<_, Option<bool>>("gene_is_regulatory_region") == Some(true) {
                            obj.insert("gene_is_regulatory_region".into(), json!(true));
                        }
                        if let Some(st) = r.get::<_, Option<i64>>("stocks_count") {
                            obj.insert("stocks".into(), json!(st));
                        }
                        if let Some(pa) = r.get::<_, Option<i64>>("paper_count") {
                            obj.insert("papers".into(), json!(pa));
                        }
                        if let Some(cl) = r.get::<_, Option<String>>("classes") {
                            obj.insert("classes".into(), json!(cl));
                        }
                        Value::Object(obj)
                    }),
                    ctx.limit,
                    ctx.offset,
                )
            }
            "genetic_toolkit" => {
                let rows = ctx
                    .query(
                        "report/gene/genetic_toolkit",
                        &[id, &ctx.fetch, &ctx.offset],
                    )
                    .await?;
                let items = rows.iter().filter_map(|row| {
                    let allele_id = row.get::<_, Option<String>>("fbal_id")?;
                    Some(json!({
                        "category": row.get::<_, String>("name"),
                        "allele_id": allele_id,
                        "symbol": row.get::<_, Option<String>>("symbol").map(|s| strip_markup(&s)),
                        "papers": row.get::<_, Option<i64>>("paper_count"),
                        "stocks": row.get::<_, Option<i64>>("stocks_count"),
                        "publications": row.get::<_, Option<i64>>("pub_count"),
                        "usage_rank": row.get::<_, i64>("usage_rank"),
                    }))
                }).collect();
                let mut page = offset_page(items, ctx.limit, ctx.offset);
                // The query always returns the seven categories, including for empty pages.
                page["categories"] = rows[0].get("categories");
                page
            }
            "protein_domains" => {
                let rows = ctx
                    .query(
                        "report/gene/protein_domains",
                        &[id, &ctx.fetch, &ctx.offset],
                    )
                    .await?;
                let mut page = offset_page(
                    rows_to_json(&rows, |row| {
                        let domain = row
                            .get::<_, Option<i32>>("domain_id")
                            .map(|_| super::polypeptide::domain_hit(row));
                        json!({"transcript_id":row.get::<_,String>("transcript_id"), "protein_id":row.get::<_,String>("protein_id"), "domain":domain})
                    }),
                    ctx.limit,
                    ctx.offset,
                );
                page["record_scope"] = json!({
                    "transcript_is_obsolete": false,
                    "protein_is_obsolete": false,
                    "domain_null_means": "The current protein has no recorded domain hit. An empty domain or missing protein length gives no evidence that the record is obsolete."
                });
                page
            }
            "transcripts" => {
                let r = ctx
                    .query("report/gene/transcripts", &[id, &ctx.fetch])
                    .await?;
                paged(
                    rows_to_json(&r, |r| {
                        json!({
                            "id": r.get::<_, String>("uniquename"),
                            "symbol": r.get::<_, Option<String>>("name"),
                            "type": r.get::<_, String>("type"),
                            "length": r.get::<_, Option<i32>>("seqlen"),
                            "polypeptide": r.get::<_, Option<String>>("polypeptide"),
                        })
                    }),
                    ctx.limit,
                )
            }
            "synonyms" => synonyms_section(ctx).await?,
            "references" => references_section(ctx).await?,
            "representative_publications" => ctx
                .representative_publications
                .as_ref()
                .and_then(|catalog| catalog.page(id, ctx.offset, ctx.limit))
                .ok_or_else(|| ToolError::BackendUnavailable {
                    tool: t,
                    message: format!(
                        "released representative publication data unavailable for {id}"
                    ),
                })?,
            "external_links" => {
                let r = ctx.query("report/gene/external_links", &[id]).await?;
                json!(rows_to_json(&r, |r| {
                    json!({
                        "database": r.get::<_, String>("db"),
                        "accession": r.get::<_, String>("accession"),
                        "url": r.get::<_, Option<String>>("url"),
                    })
                }))
            }
            other => {
                return Err(ToolError::InvalidInput {
                    tool: t,
                    arg: "sections",
                    message: format!("unknown gene section '{other}'"),
                });
            }
        })
    }
}

/// Map complete GO `evidence_code` property values to deduplicated standard 3-letter ECO codes
/// without splitting internal semicolons (e.g. `with FLYBASE:N; FB:FBgn0004647`).
fn compact_go_evidence_items(items: &[String]) -> Option<String> {
    let mut codes: Vec<String> = Vec::new();
    for raw in items {
        let part = raw.trim();
        if part.is_empty() {
            continue;
        }
        let lower = part.to_ascii_lowercase();
        let code = if lower.starts_with("inferred from direct assay") {
            Some("IDA")
        } else if lower.starts_with("inferred from mutant phenotype") {
            Some("IMP")
        } else if lower.starts_with("inferred from physical interaction") {
            Some("IPI")
        } else if lower.starts_with("inferred from genetic interaction") {
            Some("IGI")
        } else if lower.starts_with("inferred from expression pattern") {
            Some("IEP")
        } else if lower.starts_with("inferred from high throughput direct assay") {
            Some("HDA")
        } else if lower.starts_with("inferred from high throughput mutant phenotype") {
            Some("HMP")
        } else if lower.starts_with("inferred from high throughput genetic interaction") {
            Some("HGI")
        } else if lower.starts_with("inferred from high throughput expression pattern") {
            Some("HEP")
        } else if lower.starts_with("inferred from high throughput experiment") {
            Some("HTP")
        } else if lower.starts_with("inferred from biological aspect of ancestor") {
            Some("IBA")
        } else if lower.starts_with("inferred from biological aspect of descendant") {
            Some("IBD")
        } else if lower.starts_with("inferred from sequence orthology") {
            Some("ISO")
        } else if lower.starts_with("inferred from sequence alignment") {
            Some("ISA")
        } else if lower.starts_with("inferred from sequence model") {
            Some("ISM")
        } else if lower.starts_with("inferred from sequence or structural similarity") {
            Some("ISS")
        } else if lower.starts_with("inferred from genomic context") {
            Some("IGC")
        } else if lower.starts_with("inferred from reviewed computational analysis") {
            Some("RCA")
        } else if lower.starts_with("inferred from electronic annotation") {
            Some("IEA")
        } else if lower.starts_with("traceable author statement") {
            Some("TAS")
        } else if lower.starts_with("non-traceable author statement") {
            Some("NAS")
        } else if lower.starts_with("inferred by curator") {
            Some("IC")
        } else if lower.starts_with("no biological data available") {
            Some("ND")
        } else if lower.starts_with("inferred from experiment") {
            Some("EXP")
        } else {
            None
        };
        let mapped = code.unwrap_or(part).to_string();
        if !codes.contains(&mapped) {
            codes.push(mapped);
        }
    }
    (!codes.is_empty()).then(|| codes.join("; "))
}
