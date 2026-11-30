use super::{
    ReportType, SectionCtx, external_links_section, feature_identity, feature_location,
    location_json, offset_page, props_map, references_section, relationships_section,
    synonyms_section,
};
use crate::error::{ToolError, ToolResult};
use crate::output::cv_term_link;
use serde_json::{Value, json};

/// Report for feature prefixes with no dedicated page structure: clones, sequence features, natural transposons,
/// chemicals, ortholog genes, split system combinations, engineered plasmids. `name` is the class from
/// `tools::resolve::class_of`; `components` names the relationship section "components" (split system combinations
/// and plasmids, whose relationships are their parts) instead of "relationships".
pub struct GenericFeature {
    pub name: &'static str,
    pub components: bool,
}

pub const DEFAULT: &[&str] = &["identity", "location", "properties", "relationships"];
pub const DEFAULT_COMPONENTS: &[&str] = &["identity", "location", "properties", "components"];
pub const OPTIONAL: &[&str] = &["references", "synonyms", "external_links"];

async fn tss_profile(ctx: &SectionCtx) -> ToolResult<Value> {
    let rows = ctx
        .query(
            "report/sequence_feature/tss_profile",
            &[&ctx.id, &ctx.fetch, &ctx.offset],
        )
        .await?;
    let Some(profile) = rows.first() else {
        return Ok(Value::Null);
    };
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        if let Some(offset) = row.get::<_, Option<i64>>("profile_offset") {
            items.push(json!({
                "profile_offset": offset,
                "probability": row.get::<_, f64>("probability"),
                "estimated_reads": row.get::<_, i64>("estimated_reads")
            }));
        }
    }
    let mut page = offset_page(items, ctx.limit, ctx.offset);
    page["positions"] = json!(profile.get::<_, i32>("positions"));
    page["profile_strand"] = json!(profile.get::<_, &str>("strand"));
    page["total_read_count"] = json!(profile.get::<_, f64>("read_count"));
    page["dataset_id"] = json!("FBlc0000202");
    Ok(page)
}

#[async_trait::async_trait]
impl ReportType for GenericFeature {
    fn name(&self) -> &'static str {
        self.name
    }
    fn default_sections(&self) -> &'static [&'static str] {
        if self.components {
            DEFAULT_COMPONENTS
        } else {
            DEFAULT
        }
    }
    fn optional_sections(&self) -> &'static [&'static str] {
        match self.name {
            "chemical" => &["references", "synonyms", "external_links", "chemical_roles"],
            "sequence_feature" => &["references", "synonyms", "external_links", "tss_profile"],
            _ => OPTIONAL,
        }
    }

    fn offset_sections(&self) -> &'static [&'static str] {
        match self.name {
            "chemical" => &["references", "chemical_roles"],
            "sequence_feature" => &["references", "tss_profile"],
            _ => &["references"],
        }
    }

    async fn location(&self, ctx: &SectionCtx) -> ToolResult<Option<(String, i64, i64)>> {
        Ok(feature_location(ctx).await?.map(|l| l.jbrowse()))
    }

    async fn section(&self, ctx: &SectionCtx, name: &str) -> ToolResult<Value> {
        Ok(match name {
            "identity" => feature_identity(ctx).await?,
            "location" => location_json(&feature_location(ctx).await?),
            "properties" => Value::Object(props_map(
                &ctx.query("report/common/props_all", &[&ctx.id]).await?,
            )),
            "relationships" if !self.components => relationships_section(ctx).await?,
            "components" if self.components => relationships_section(ctx).await?,
            "tss_profile" if self.name == "sequence_feature" => tss_profile(ctx).await?,
            "chemical_roles" if self.name == "chemical" => {
                let roles = ctx.release_terms.as_ref()
                    .and_then(|catalog| catalog.chemical_roles(&ctx.id))
                    .ok_or_else(|| ToolError::BackendUnavailable {
                        tool: ctx.tool,
                        message: "chemical roles require a matching release projection with role associations".into()
                    })?;
                let rows = roles.skip(ctx.offset as usize).take(ctx.fetch as usize).map(|(id, term)| {
                    json!({"id": id, "name": term.name, "definition": term.definition, "link": cv_term_link(id)})
                }).collect();
                let mut page = offset_page(rows, ctx.limit, ctx.offset);
                page["source"] =
                    json!(format!("https://flybase.org/api/chemical/roles/{}", ctx.id));
                page
            }
            "references" => references_section(ctx).await?,
            "synonyms" => synonyms_section(ctx).await?,
            "external_links" => external_links_section(ctx).await?,
            other => {
                return Err(ToolError::InvalidInput {
                    tool: ctx.tool,
                    arg: "sections",
                    message: format!("unknown {} section '{other}'", self.name),
                });
            }
        })
    }
}
