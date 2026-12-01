use super::{
    ReportType, SectionCtx, offset_page, paged, props_map, reference_page, rows_to_json,
    secondary_id_page, strip_markup, synonym_row,
};
use crate::error::{ToolError, ToolResult};
use serde_json::{Value, json};

/// Cell lines, strains, and libraries share one table shape (record, props, pub, synonym, and for two of them
/// cvterm and feature link tables), so one type serves all three; `kind` selects the SQL directory.
pub struct Record {
    pub kind: &'static str,
}

pub const DEFAULT: &[&str] = &["identity", "properties", "references"];
const OPTIONAL_BASIC: &[&str] = &["synonyms"];
const OPTIONAL_LINKED: &[&str] = &["synonyms", "cvterms", "features"];

#[async_trait::async_trait]
impl ReportType for Record {
    fn name(&self) -> &'static str {
        self.kind
    }
    fn default_sections(&self) -> &'static [&'static str] {
        DEFAULT
    }
    fn optional_sections(&self) -> &'static [&'static str] {
        match self.kind {
            "strain" => OPTIONAL_BASIC,
            "library" => &[
                "synonyms",
                "cvterms",
                "features",
                "secondary_ids",
                "relationships",
                "deposited_files",
                "strains",
                "cell_lines",
            ],
            _ => OPTIONAL_LINKED,
        }
    }

    fn offset_sections(&self) -> &'static [&'static str] {
        if self.kind == "library" {
            &[
                "features",
                "references",
                "secondary_ids",
                "relationships",
                "deposited_files",
                "strains",
                "cell_lines",
            ]
        } else {
            &["references"]
        }
    }

    async fn section(&self, ctx: &SectionCtx, name: &str) -> ToolResult<Value> {
        let id = &ctx.id;
        let q = |section: &str| format!("report/{}/{section}", self.kind);
        Ok(match name {
            "identity" => {
                let r = ctx.query(&q("identity"), &[id]).await?;
                let r = r.first().ok_or_else(|| ToolError::NotFound {
                    tool: ctx.tool,
                    message: format!("{id} not found"),
                })?;
                json!({"id": id, "name": r.get::<_, Option<String>>("name"), "species": r.get::<_, Option<String>>("species"), "type": r.get::<_, Option<String>>("type")})
            }
            "properties" => Value::Object(props_map(&ctx.query(&q("props"), &[id]).await?)),
            "references" => reference_page(ctx, &q("references")).await?,
            "secondary_ids" if self.kind == "library" => {
                secondary_id_page(ctx, "report/library/secondary_ids").await?
            }
            "relationships" if self.kind == "library" => {
                let rows = ctx
                    .query(
                        "report/library/relationships",
                        &[id, &ctx.fetch, &ctx.offset],
                    )
                    .await?;
                offset_page(
                    rows_to_json(&rows, |r| {
                        json!({
                            "subject": {
                                "id": r.get::<_, String>("subject_id"),
                                "name": r.get::<_, Option<String>>("subject_name"),
                                "type": r.get::<_, String>("subject_type"),
                            },
                            "relationship": r.get::<_, String>("relationship"),
                            "object": {
                                "id": r.get::<_, String>("object_id"),
                                "name": r.get::<_, Option<String>>("object_name"),
                                "type": r.get::<_, String>("object_type"),
                            },
                        })
                    }),
                    ctx.limit,
                    ctx.offset,
                )
            }
            "deposited_files" if self.kind == "library" => {
                let rows = ctx
                    .query(
                        "report/library/deposited_files",
                        &[id, &ctx.fetch, &ctx.offset],
                    )
                    .await?;
                offset_page(
                    rows_to_json(&rows, |r| {
                        json!({
                            "owner_id": id,
                            "url": r.get::<_, String>("url"),
                            "file_type": r.get::<_, Option<String>>("file_type"),
                            "file_size": r.get::<_, Option<String>>("file_size"),
                            "description": r.get::<_, Option<String>>("description"),
                            "reference_ids": r.get::<_, Vec<String>>("reference_ids"),
                        })
                    }),
                    ctx.limit,
                    ctx.offset,
                )
            }
            "synonyms" => json!(rows_to_json(
                &ctx.query(&q("synonyms"), &[id]).await?,
                synonym_row
            )),
            "cvterms" if self.kind != "strain" => {
                let r = ctx.query(&q("cvterms"), &[id]).await?;
                json!(rows_to_json(
                    &r,
                    |r| json!({"vocabulary": r.get::<_, String>("vocabulary"), "term": r.get::<_, String>("term"), "term_id": r.get::<_, String>("term_id")})
                ))
            }
            "strains" | "cell_lines" if self.kind == "library" => {
                let rows = ctx.query(&q(name), &[id, &ctx.fetch, &ctx.offset]).await?;
                offset_page(
                    rows_to_json(&rows, |row| {
                        json!({
                            "id": row.get::<_, String>("id"),
                            "name": row.get::<_, Option<String>>("name").map(|s| strip_markup(&s)),
                            "references": row.get::<_, Vec<String>>("references"),
                        })
                    }),
                    ctx.limit,
                    ctx.offset,
                )
            }
            "features" if self.kind != "strain" => {
                let rows = if self.kind == "library" {
                    ctx.query(
                        &q("features"),
                        &[id, &ctx.fetch, &ctx.offset, &ctx.library_feature_class],
                    )
                    .await?
                } else {
                    ctx.query(&q("features"), &[id, &ctx.fetch, &0i64]).await?
                };
                let items = rows_to_json(&rows, |r| {
                    let mut item = json!({
                        "id": r.get::<_, String>("id"),
                        "symbol": r.get::<_, Option<String>>("symbol").map(|s| strip_markup(&s)),
                        "type": r.get::<_, String>("type"),
                    });
                    if self.kind == "library" {
                        item["roles"] = json!(r.get::<_, Vec<String>>("roles"));
                    }
                    item
                });
                if self.kind != "library" {
                    return Ok(paged(items, ctx.limit));
                }
                let mut v = offset_page(items, ctx.limit, ctx.offset);
                let n = ctx
                    .query(
                        "report/library/feature_count",
                        &[id, &ctx.library_feature_class],
                    )
                    .await?;
                v["total"] = json!(n[0].get::<_, i64>("n"));
                v
            }
            other => {
                return Err(ToolError::InvalidInput {
                    tool: ctx.tool,
                    arg: "sections",
                    message: format!("unknown {} section '{other}'", self.kind),
                });
            }
        })
    }
}
