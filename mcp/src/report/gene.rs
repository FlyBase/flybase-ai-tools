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
                    let mut entry = json!({
                        "term_id": format!("GO:{}", row.get::<_, String>("accession")),
                        "term": row.get::<_, String>("term"),
                        "evidence": row.get::<_, Option<String>>("evidence"),
                        "qualifier": qualifier,
                        "is_experimental": row.get::<_, bool>("is_experimental"),
                    });
                    if full {
                        let negated: bool = row.get("is_not");
                        entry["negated"] = json!(negated);
                        entry["reference_id"] = json!(row.get::<_, String>("reference_id"));
                        if negated {
                            entry["qualifier"] = json!(match qualifier {
                                Some(relation) => format!("NOT|{relation}"),
                                None => "NOT".to_owned(),
                            });
                        }
                    }
                    if let Some(Value::Array(a)) = by_aspect.get_mut(&aspect) {
                        a.push(entry);
                    }
                }
                if name == "go_summary" {
                    for v in by_aspect.values_mut() {
                        if let Value::Array(a) = v {
                            let mut seen = HashSet::new();
                            a.retain(|e| {
                                seen.insert(e["term_id"].as_str().unwrap_or("").to_string())
                            });
                            a.truncate(ctx.limit as usize);
                        }
                    }
                }
                Value::Object(by_aspect)
            }
            "ortholog_count" => {
                let r = ctx.query("report/gene/ortholog_count", &[id]).await?;
                json!(r.first().map(|r| r.get::<_, i64>("n")).unwrap_or(0))
            }
            "phenotype_summary" => {
                let r = ctx
                    .query("report/gene/phenotype_summary", &[id, &ctx.fetch])
                    .await?;
                paged(
                    rows_to_json(&r, |r| {
                        json!({
                            "phenotype": r.get::<_, String>("term"),
                            "term_id": r.get::<_, Option<String>>("term_id"),
                            "allele_count": r.get::<_, i64>("allele_count"),
                        })
                    }),
                    ctx.limit,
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
                        json!({
                            "id": r.get::<_, Option<String>>("fbal_id"),
                            "symbol": r.get::<_, Option<String>>("symbol").map(|s| strip_markup(&s)),
                            "is_construct": r.get::<_, Option<bool>>("is_construct"),
                            "is_alleleof": r.get::<_, Option<bool>>("is_alleleof"),
                            "gene_is_regulatory_region": r.get::<_, Option<bool>>("gene_is_regulatory_region"),
                            "stocks": r.get::<_, Option<i64>>("stocks_count"),
                            "papers": r.get::<_, Option<i64>>("paper_count"),
                            "classes": r.get::<_, Option<String>>("classes"),
                        })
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
