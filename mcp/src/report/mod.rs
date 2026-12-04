//! Report page sections for `get_report`. One `ReportType` per FlyBase ID prefix.
pub mod aberration;
pub mod allele;
pub mod balancer;
pub mod construct;
mod curated_text;
pub mod cvterm;
pub mod disease;
pub mod experimental_tool;
pub mod feature;
pub mod gene;
pub mod group;
pub mod image;
pub mod insertion;
pub mod physical_interaction;
pub mod polypeptide;
pub mod record;
pub mod reference;
pub mod segment;
pub mod stock;
mod testis_specificity;
pub mod transcript;

use crate::{
    backends::{
        chado::Chado,
        release_images::{ImageRecord, is_image_id},
        release_terms::{ReleaseTerm, ReleaseTerms, vocabulary},
    },
    error::{ToolError, ToolResult},
};
use deadpool_postgres::Object;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use tokio_postgres::{Row, types::ToSql};

/// Chado-backed reports share one pooled connection across sections. Concurrent queries pipeline on that
/// connection. Release term and image sections read directly from in-memory catalogs.
pub struct SectionCtx {
    pub(crate) variant_consequences:
        Option<Arc<crate::backends::variant_consequences::VariantConsequences>>,
    pub(crate) release_terms: Option<Arc<ReleaseTerms>>,
    pub source: SectionSource,
    pub(crate) representative_publications:
        Option<Arc<crate::backends::representative_publications::RepresentativePublications>>,
    pub(crate) expression: crate::report::gene::ExpressionSources,
    pub tool: &'static str,
    pub id: String,
    pub limit: i64,
    /// `limit + 1`: list sections fetch one extra row so `paged` can set `has_more`.
    pub fetch: i64,
    /// Optional FlyBase ID prefix for the feature members of a library.
    pub library_feature_class: Option<String>,
    /// Rows to skip in a pageable list when the request includes `offset`.
    pub offset: i64,
    /// True when the caller omitted both `sections` and `limit_per_section` (compact overview caps).
    pub default_overview: bool,
}

// Keep the pooled handle inline so existing Chado-backed reports need no extra allocation.
#[allow(clippy::large_enum_variant)]
pub enum SectionSource {
    Chado(Object),
    ReleaseTerm(Arc<ReleaseTerm>),
    ReleaseImage(Arc<ImageRecord>),
}

impl crate::server::FlyBaseServer {
    pub(crate) async fn report_context(
        &self,
        tool: &'static str,
        mut id: String,
        limit: i64,
        offset: i64,
    ) -> ToolResult<SectionCtx> {
        let source = if let Some(vocabulary) = vocabulary(&id) {
            let catalog =
                self.release_terms
                    .as_ref()
                    .ok_or_else(|| ToolError::BackendUnavailable {
                        tool,
                        message: format!(
                            "{vocabulary} term data is unavailable for {}",
                            self.release
                        ),
                    })?;
            let (canonical_id, term) = catalog.get(&id).ok_or_else(|| ToolError::NotFound {
                tool,
                message: format!("{id} is not a term in the {vocabulary} vocabulary"),
            })?;
            if id != canonical_id {
                id = canonical_id.into();
            }
            SectionSource::ReleaseTerm(term)
        } else if is_image_id(&id) {
            let catalog =
                self.release_images
                    .as_ref()
                    .ok_or_else(|| ToolError::BackendUnavailable {
                        tool,
                        message: format!("image report data is unavailable for {}", self.release),
                    })?;
            let image = catalog.get(&id).ok_or_else(|| ToolError::NotFound {
                tool,
                message: format!("{id} is not a released FlyBase image"),
            })?;
            SectionSource::ReleaseImage(image)
        } else {
            SectionSource::Chado(self.chado.get(tool).await?)
        };
        Ok(SectionCtx {
            variant_consequences: self.variant_consequences.clone(),
            release_terms: self.release_terms.clone(),
            source,
            representative_publications: self.representative_publications.clone(),
            expression: self.expression.clone(),
            tool,
            id,
            limit,
            fetch: limit + 1,
            library_feature_class: None,
            offset,
            default_overview: false,
        })
    }
}

impl SectionCtx {
    pub(crate) async fn variant_consequence_page(&self) -> ToolResult<Value> {
        let catalog =
            self.variant_consequences
                .clone()
                .ok_or_else(|| ToolError::BackendUnavailable {
                    tool: self.tool,
                    message: "variant consequence data is not configured".into(),
                })?;
        let owner = self.id.clone();
        let (limit, offset) = (self.limit, self.offset);
        tokio::task::spawn_blocking(move || catalog.page(&owner, limit, offset))
            .await
            .map_err(|_| ToolError::BackendUnavailable {
                tool: self.tool,
                message: "variant consequence lookup interrupted".into(),
            })?
    }

    pub async fn query(&self, name: &str, params: &[&(dyn ToSql + Sync)]) -> ToolResult<Vec<Row>> {
        match &self.source {
            SectionSource::Chado(conn) => Chado::query_on(conn, self.tool, name, params).await,
            SectionSource::ReleaseTerm(_) | SectionSource::ReleaseImage(_) => {
                Err(ToolError::BackendUnavailable {
                    tool: self.tool,
                    message: "this record has no Chado report data".into(),
                })
            }
        }
    }
}

#[async_trait::async_trait]
pub trait ReportType: Send + Sync {
    fn name(&self) -> &'static str;
    fn default_sections(&self) -> &'static [&'static str];
    fn optional_sections(&self) -> &'static [&'static str];
    async fn section(&self, ctx: &SectionCtx, name: &str) -> ToolResult<Value>;
    /// False for types whose IDs are not resolved through resolve_ids (vocabulary terms and images).
    fn resolves_feature_id(&self) -> bool {
        true
    }
    /// List sections that allow offsets when requested individually.
    fn offset_sections(&self) -> &'static [&'static str] {
        if self.default_sections().contains(&"references")
            || self.optional_sections().contains(&"references")
        {
            &["references"]
        } else {
            &[]
        }
    }
    /// Chromosome, fmin (0-based), fmax for a JBrowse link, if the entity is located.
    async fn location(&self, _ctx: &SectionCtx) -> ToolResult<Option<(String, i64, i64)>> {
        Ok(None)
    }
}

/// Every ID prefix in spec 4.5 with the label `get_report`'s description uses for it. The description must name
/// exactly the labels whose prefix `for_id` dispatches (unit test in tools/report.rs).
pub const PREFIX_LABELS: &[(&str, &str)] = &[
    ("FBgn", "genes"),
    ("FBal", "alleles"),
    ("FBti", "insertions"),
    ("FBtp", "constructs"),
    ("FBto", "experimental tools"),
    ("FBtr", "transcripts"),
    ("FBpp", "polypeptides"),
    ("FBab", "aberrations"),
    ("FBba", "balancers"),
    ("FBst", "stocks"),
    ("FBrf", "references"),
    ("FBgg", "gene groups"),
    ("FBhh", "disease models"),
    ("FBtc", "cell lines"),
    ("FBsn", "strains"),
    ("FBlc", "libraries"),
    ("GO:0", "vocabulary terms"),
    ("FBcl", "clones"),
    ("FBsf", "sequence features"),
    ("FBte", "natural transposons"),
    ("FBch", "chemicals"),
    ("FBog", "ortholog genes"),
    ("FBco", "split system combinations"),
    ("FBmc", "plasmids"),
    ("FBms", "molecular segments"),
    ("FBim", "images"),
    ("FBig", "physical interactions"),
];

pub fn for_id(id: &str) -> Option<Box<dyn ReportType>> {
    if cvterm::parse_term_id(id).is_some() {
        return Some(Box::new(cvterm::CvTerm::for_id(id)));
    }
    match id.get(..4).unwrap_or("") {
        "FBal" => Some(Box::new(allele::Allele)),
        "FBgn" => Some(Box::new(gene::Gene)),
        "FBig" => Some(Box::new(physical_interaction::PhysicalInteraction)),
        "FBrf" => Some(Box::new(reference::Reference)),
        "FBst" => Some(Box::new(stock::Stock)),
        "FBti" => Some(Box::new(insertion::Insertion)),
        "FBtp" => Some(Box::new(construct::Construct)),
        "FBms" => Some(Box::new(segment::MolecularSegment)),
        "FBto" => Some(Box::new(experimental_tool::ExperimentalTool)),
        "FBtr" => Some(Box::new(transcript::Transcript)),
        "FBpp" => Some(Box::new(polypeptide::Polypeptide)),
        "FBab" => Some(Box::new(aberration::Aberration)),
        "FBba" => Some(Box::new(balancer::Balancer)),
        "FBim" if is_image_id(id) => Some(Box::new(image::Image)),
        "FBgg" => Some(Box::new(group::Group)),
        "FBhh" => Some(Box::new(disease::Disease)),
        "FBtc" => Some(Box::new(record::Record { kind: "cell_line" })),
        "FBsn" => Some(Box::new(record::Record { kind: "strain" })),
        "FBlc" => Some(Box::new(record::Record { kind: "library" })),
        "FBcl" | "FBsf" | "FBte" | "FBch" | "FBog" => Some(Box::new(feature::GenericFeature {
            name: crate::tools::resolve::class_of(id),
            components: false,
        })),
        "FBco" | "FBmc" => Some(Box::new(feature::GenericFeature {
            name: crate::tools::resolve::class_of(id),
            components: true,
        })),
        _ => None,
    }
}

/// Page a list section: callers fetch `limit + 1` rows and pass them here.
pub fn paged(rows: Vec<Value>, limit: i64) -> Value {
    let has_more = rows.len() as i64 > limit;
    let items: Vec<Value> = rows.into_iter().take(limit as usize).collect();
    json!({ "items": items, "has_more": has_more, "count_shown": items.len() })
}

pub fn rows_to_json(rows: &[Row], f: impl Fn(&Row) -> Value) -> Vec<Value> {
    rows.iter().map(f).collect()
}

/// True when `prefix` inside `@PREFIX:label@` is a FlyBase or ontology link ID
/// (as opposed to a colon-bearing symbol like `@Tag:HA@` or `@GAL4(DBD)::Zip-@`).
pub(super) fn is_markup_link_id(prefix: &str) -> bool {
    if let Some(rest) = prefix.strip_prefix("FB") {
        return rest.len() >= 3
            && rest.as_bytes()[..2].iter().all(u8::is_ascii_lowercase)
            && rest.as_bytes()[2..].iter().all(u8::is_ascii_digit);
    }
    for (stem, min_digits) in [("SO", 4), ("GO", 4), ("DOID", 2), ("CHEBI", 2)] {
        if let Some(digits) = prefix.strip_prefix(stem) {
            return digits.len() >= min_digits && digits.bytes().all(|b| b.is_ascii_digit());
        }
    }
    false
}

/// True when `tag` inside `<tag>` is a FlyBase/HTML markup tag (e.g. `up`, `/up`, `down`, `i`, `em`, `note`),
/// rather than a literal `<` in a symbol (`P{Yp1-scs<lacZ}`) or comparison (`p < 0.05 and fold > 2`).
fn is_markup_tag(tag: &str) -> bool {
    let name = if let Some(n) = tag.strip_prefix('/') {
        n
    } else {
        tag.strip_suffix('/').unwrap_or(tag)
    };
    (1..=12).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase())
}

fn strip_tags_into(mut rest: &str, out: &mut String) {
    while let Some((before, after_lt)) = rest.split_once('<') {
        out.push_str(before);
        if let Some(gt) = after_lt.find(['<', '>'])
            && after_lt.as_bytes()[gt] == b'>'
        {
            let tag = &after_lt[..gt];
            if is_markup_tag(tag) {
                match tag {
                    "up" | "down" => out.push('['),
                    "/up" | "/down" => out.push(']'),
                    _ => {}
                }
                rest = &after_lt[gt + 1..];
                continue;
            }
        }
        out.push('<');
        rest = after_lt;
    }
    out.push_str(rest);
}

/// Remove FlyBase inline markup such as `@SO0001217:protein_coding_gene@`, `@FBgn0000490:dpp@`, and `<up>...</up>`.
pub fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some((before, after_at)) = rest.split_once('@') {
        strip_tags_into(before, &mut out);
        if let Some((inner, tail)) = after_at.split_once('@')
            && !inner.contains('\n')
        {
            let label = inner
                .split_once(':')
                .and_then(|(prefix, label)| is_markup_link_id(prefix).then_some(label))
                .unwrap_or(inner);
            strip_tags_into(label, &mut out);
            rest = tail;
        } else {
            out.push('@');
            rest = after_at;
        }
    }
    strip_tags_into(rest, &mut out);
    out
}

/// A golden-path location as chado stores it (fmin 0-based, fmax 1-based, strand 1, -1, or 0).
pub struct Location {
    pub chromosome: String,
    pub fmin: i64,
    pub fmax: i64,
    pub strand: i16,
}

impl Location {
    pub fn jbrowse(&self) -> (String, i64, i64) {
        (self.chromosome.clone(), self.fmin, self.fmax)
    }
}

/// `{"error": code, "message": ...}` in place of a section that failed (see tools/report.rs).
pub fn section_error(e: &ToolError) -> Value {
    json!({ "error": e.code(), "message": e.to_string() })
}

/// True when the test harness has asked for the test-only sections (`__timeout_probe`). Never set in production.
pub fn test_sections_enabled() -> bool {
    std::env::var("FLYBASE_MCP_TEST_SECTIONS").is_ok_and(|v| v == "1")
}

/// Build a citation, omitting null fields and default `is_obsolete: false`.
pub fn pub_row(r: &Row) -> Value {
    let mut item = Map::new();
    item.insert("id".into(), json!(r.get::<_, String>("uniquename")));
    if let Some(c) = r.get::<_, Option<String>>("miniref") {
        item.insert("citation".into(), json!(c));
    }
    if let Some(y) = r.get::<_, Option<String>>("pyear") {
        item.insert("year".into(), json!(y));
    }
    if let Some(pmid) = r.get::<_, Option<String>>("pmid") {
        item.insert("pubmed_id".into(), json!(pmid));
    }
    if let Ok(Some(true)) = r.try_get::<_, Option<bool>>("is_obsolete") {
        item.insert("is_obsolete".into(), json!(true));
    }
    Value::Object(item)
}

/// Identity of any feature: `{id, symbol, name, species, type, length}`; NotFound when the ID is not a current feature.
pub async fn feature_identity(ctx: &SectionCtx) -> ToolResult<Value> {
    let r = ctx
        .query("report/common/feature_identity", &[&ctx.id])
        .await?;
    let r = r.first().ok_or_else(|| ToolError::NotFound {
        tool: ctx.tool,
        message: format!("{} not found", ctx.id),
    })?;
    Ok(json!({
        "id": ctx.id,
        "symbol": r.get::<_, Option<String>>("symbol").map(|s| strip_markup(&s)),
        "name": r.get::<_, Option<String>>("fullname").map(|s| strip_markup(&s)),
        "species": r.get::<_, Option<String>>("species"),
        "type": r.get::<_, Option<String>>("type"),
        "length": r.get::<_, Option<i32>>("seqlen"),
    }))
}

pub async fn feature_location(ctx: &SectionCtx) -> ToolResult<Option<Location>> {
    let rows = ctx.query("report/common/location", &[&ctx.id]).await?;
    Ok(rows.first().and_then(|r| {
        Some(Location {
            chromosome: r.get::<_, Option<String>>("chromosome")?,
            fmin: i64::from(r.get::<_, Option<i32>>("fmin")?),
            fmax: i64::from(r.get::<_, Option<i32>>("fmax")?),
            strand: r.get::<_, Option<i16>>("strand").unwrap_or(0),
        })
    }))
}

/// `{located, chromosome, start, end, strand}` with start 1-based; a zero-length location (an insertion site
/// between two bases) is the point start = end = fmax, as in `map_features`.
pub fn location_json(loc: &Option<Location>) -> Value {
    match loc {
        None => json!({ "located": false }),
        Some(l) => json!({
            "located": true,
            "chromosome": l.chromosome,
            "start": if l.fmin >= l.fmax { l.fmax } else { l.fmin + 1 },
            "end": l.fmax,
            "strand": l.strand,
        }),
    }
}

/// Selected featureprops as `type -> [values in rank order]`, markup stripped.
pub async fn props(ctx: &SectionCtx, types: &[&str]) -> ToolResult<Map<String, Value>> {
    let types: Vec<String> = types.iter().map(|t| t.to_string()).collect();
    let rows = ctx.query("report/common/props", &[&ctx.id, &types]).await?;
    Ok(props_map(&rows))
}

pub async fn references_section(ctx: &SectionCtx) -> ToolResult<Value> {
    reference_page(ctx, "report/common/references").await
}

pub async fn reference_page(ctx: &SectionCtx, query: &str) -> ToolResult<Value> {
    let rows = ctx
        .query(query, &[&ctx.id, &ctx.fetch, &ctx.offset])
        .await?;
    Ok(offset_page(
        rows_to_json(&rows, pub_row),
        ctx.limit,
        ctx.offset,
    ))
}

/// Add a continuation offset to a list that supports it.
pub fn offset_page(rows: Vec<Value>, limit: i64, offset: i64) -> Value {
    let next_offset = (rows.len() > limit as usize).then_some(offset + limit);
    let mut page = paged(rows, limit);
    page["next_offset"] = json!(next_offset);
    page
}

/// `{name, kind, is_current}` from any synonyms query with columns name, kind, is_current (feature, grp, humanhealth,
/// cell_line, strain, library).
pub fn synonym_row(r: &Row) -> Value {
    json!({
        "name": strip_markup(&r.get::<_, String>("name")),
        "kind": r.get::<_, String>("kind"),
        "is_current": r.get::<_, bool>("is_current"),
    })
}

pub async fn secondary_id_page(ctx: &SectionCtx, query: &str) -> ToolResult<Value> {
    let rows = ctx
        .query(query, &[&ctx.id, &ctx.fetch, &ctx.offset])
        .await?;
    Ok(offset_page(
        rows_to_json(&rows, |row| json!(row.get::<_, &str>("id"))),
        ctx.limit,
        ctx.offset,
    ))
}

pub async fn synonyms_section(ctx: &SectionCtx) -> ToolResult<Value> {
    let r = ctx.query("report/common/synonyms", &[&ctx.id]).await?;
    Ok(json!(rows_to_json(&r, synonym_row)))
}

/// Property rows (columns type, value, rank, in rank order) as `type -> [values]`, markup stripped. Shared by the
/// feature props queries and the cell line, strain, and library props queries.
pub fn props_map(rows: &[Row]) -> Map<String, Value> {
    let mut out = Map::new();
    for r in rows {
        if let Some(v) = r.get::<_, Option<String>>("value") {
            out.entry(r.get::<_, String>("type"))
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .expect("array")
                .push(json!(strip_markup(&v)));
        }
    }
    out
}

/// gene/external_links.sql joins feature by uniquename, so it serves every feature type.
pub async fn external_links_section(ctx: &SectionCtx) -> ToolResult<Value> {
    let r = ctx.query("report/gene/external_links", &[&ctx.id]).await?;
    Ok(json!(rows_to_json(&r, |r| {
        json!({
            "database": r.get::<_, String>("db"),
            "accession": r.get::<_, String>("accession"),
            "url": r.get::<_, Option<String>>("url"),
        })
    })))
}

pub async fn relationships_section(ctx: &SectionCtx) -> ToolResult<Value> {
    let r = ctx
        .query("report/common/relationships", &[&ctx.id, &ctx.fetch])
        .await?;
    Ok(paged(
        rows_to_json(&r, |r| {
            json!({
                "relationship": r.get::<_, String>("relationship"),
                "direction": r.get::<_, String>("direction"),
                "id": r.get::<_, String>("other_id"),
                "symbol": r.get::<_, Option<String>>("other_symbol").map(|s| strip_markup(&s)),
                "type": r.get::<_, String>("other_type"),
            })
        }),
        ctx.limit,
    ))
}

/// Current libraries linked directly to the feature, with their association roles.
pub async fn associated_datasets(ctx: &SectionCtx) -> ToolResult<Value> {
    let rows = ctx
        .query(
            "report/common/associated_datasets",
            &[&ctx.id, &ctx.fetch, &ctx.offset],
        )
        .await?;
    let count = ctx
        .query("report/common/associated_dataset_count", &[&ctx.id])
        .await?;
    let mut page = offset_page(
        rows_to_json(&rows, |row| {
            json!({
                "id": row.get::<_, String>("id"),
                "name": row.get::<_, Option<String>>("name").map(|s| strip_markup(&s)),
                "type": row.get::<_, String>("type"),
                "roles": row.get::<_, Vec<String>>("roles"),
            })
        }),
        ctx.limit,
        ctx.offset,
    );
    page["total"] = json!(count[0].get::<_, i64>("total"));
    Ok(page)
}

/// Stocks from the derived_stock_* featureprops via flybase.get_stocks (insertions, aberrations, balancers, constructs).
pub async fn stocks_section(ctx: &SectionCtx) -> ToolResult<Value> {
    let r = ctx
        .query("report/common/stocks", &[&ctx.id, &ctx.fetch])
        .await?;
    Ok(paged(
        rows_to_json(&r, |r| {
            json!({
                "id": r.get::<_, Option<String>>("id"),
                "provider": r.get::<_, Option<String>>("provider"),
                "stock_number": r.get::<_, Option<String>>("stock_number"),
                "genotype": r.get::<_, Option<String>>("genotype").map(|s| strip_markup(&s)),
            })
        }),
        ctx.limit,
    ))
}

pub async fn stock_count_section(ctx: &SectionCtx) -> ToolResult<Value> {
    let r = ctx.query("report/common/stock_count", &[&ctx.id]).await?;
    Ok(json!(r.first().map(|r| r.get::<_, i64>("n")).unwrap_or(0)))
}

/// `phenotype_summary` and `phenotypes` for any feature that appears in genotypes (alleles, aberrations, balancers).
pub async fn phenotype_section(ctx: &SectionCtx, name: &str) -> ToolResult<Value> {
    Ok(match name {
        "phenotype_summary" => {
            let r = ctx
                .query("report/allele/phenotype_summary", &[&ctx.id, &ctx.fetch])
                .await?;
            paged(
                rows_to_json(
                    &r,
                    |r| json!({"phenotype": r.get::<_, String>("term"), "term_id": r.get::<_, Option<String>>("term_id"), "statements": r.get::<_, i64>("statements")}),
                ),
                ctx.limit,
            )
        }
        _ => {
            let offset_enabled = ctx.id.starts_with("FBal");
            let offset = if offset_enabled { ctx.offset } else { 0 };
            let r = ctx
                .query("report/allele/phenotypes", &[&ctx.id, &ctx.fetch, &offset])
                .await?;
            let rows = rows_to_json(&r, |r| {
                json!({
                    "genotype": strip_markup(&r.get::<_, String>("genotype")),
                    "genotype_feature_ids": r.get::<_, Vec<String>>("genotype_feature_ids"),
                    "phenotype": r.get::<_, Option<String>>("phenotype"),
                    "term_id": r.get::<_, Option<String>>("term_id"),
                    "qualifiers": r.get::<_, Option<String>>("qualifiers"),
                    "qualifier_terms": r.get::<_, Value>("qualifier_terms"),
                    "condition": r.get::<_, Option<String>>("condition"),
                    "reference": r.get::<_, String>("reference"),
                    "citation": r.get::<_, Option<String>>("miniref"),
                })
            });
            if offset_enabled {
                offset_page(rows, ctx.limit, offset)
            } else {
                paged(rows, ctx.limit)
            }
        }
    })
}

/// Test-only section that exceeds the light statement timeout, so tests can see a per-section error.
pub async fn timeout_probe(ctx: &SectionCtx) -> ToolResult<Value> {
    let r = ctx.query("report/common/timeout_probe", &[]).await?;
    Ok(json!(r.len()))
}

pub fn jbrowse_link(chromosome: &str, fmin: i64, fmax: i64) -> String {
    let pad = ((fmax - fmin) / 10).max(500);
    format!(
        "https://flybase.org/jbrowse2/?config=dmel/config.json&assembly=dmel&loc={}:{}..{}&tracks=Gene&tracklist=true",
        chromosome,
        (fmin - pad).max(1),
        fmax + pad
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markup_is_stripped() {
        assert_eq!(
            strip_markup("@SO0001217:protein_coding_gene@"),
            "protein_coding_gene"
        );
        assert_eq!(
            strip_markup("@GO0003674:molecular_function@"),
            "molecular_function"
        );
        assert_eq!(strip_markup("@FBgn0000490:dpp@"), "dpp");
        assert_eq!(strip_markup("@FBgn0004647:N<up>55e11</up>@"), "N[55e11]");
        assert_eq!(strip_markup("N<up>55e11</up>"), "N[55e11]");
        assert_eq!(strip_markup("plain"), "plain");
        assert_eq!(strip_markup("P{Yp1-scs<lacZ}"), "P{Yp1-scs<lacZ}");
        // Colon-bearing symbols inside @...@ must not be truncated.
        assert_eq!(strip_markup("@P{UAS-mCD8::GFP}@"), "P{UAS-mCD8::GFP}");
        assert_eq!(strip_markup("@GAL4(DBD)::Zip-@"), "GAL4(DBD)::Zip-");
        assert_eq!(strip_markup("@Tag:HA@"), "Tag:HA");
        assert_eq!(
            strip_markup("@P{lacW}snRNA:U4:39B<up>k09410</up>@"),
            "P{lacW}snRNA:U4:39B[k09410]"
        );
        // Unpaired @ and non-tag <...> spans must be preserved literally.
        assert_eq!(
            strip_markup("contact foo@bar.edu; note: text"),
            "contact foo@bar.edu; note: text"
        );
        assert_eq!(
            strip_markup("P{Yp1-scs<lacZ} w<up>1118</up>"),
            "P{Yp1-scs<lacZ} w[1118]"
        );
        assert_eq!(
            strip_markup("P{Yp1-scs<lacZ}|foo|P{other<up>1</up>}"),
            "P{Yp1-scs<lacZ}|foo|P{other[1]}"
        );
        assert_eq!(
            strip_markup("p < 0.05 and fold > 2"),
            "p < 0.05 and fold > 2"
        );
        assert_eq!(strip_markup("<i>Drosophila</i>"), "Drosophila");
    }
    #[test]
    fn paging() {
        let p = paged(vec![json!(1), json!(2), json!(3)], 2);
        assert_eq!(p["has_more"], true);
        assert_eq!(p["count_shown"], 2);
    }
    #[test]
    fn jbrowse_link_pads_and_clamps() {
        let l = jbrowse_link("X", 100, 200);
        assert!(l.contains("loc=X:1..700"), "{l}");
        assert!(for_id("FBgn0004647").is_some());
        assert_eq!(for_id("FBal0012701").unwrap().name(), "allele");
        assert_eq!(for_id("FBrf0227604").unwrap().name(), "reference");
        assert_eq!(for_id("FBst0028813").unwrap().name(), "stock");
        assert_eq!(for_id("FBti0000488").unwrap().name(), "insertion");
        assert_eq!(for_id("FBtp0000743").unwrap().name(), "construct");
        assert_eq!(for_id("FBtr0070507").unwrap().name(), "transcript");
        assert_eq!(for_id("FBpp0070483").unwrap().name(), "polypeptide");
        assert_eq!(for_id("FBab0000001").unwrap().name(), "aberration");
        assert_eq!(for_id("FBba0000003").unwrap().name(), "balancer");
        assert_eq!(for_id("FBgg0000040").unwrap().name(), "gene_group");
        assert_eq!(for_id("FBhh0000679").unwrap().name(), "disease_model");
        assert_eq!(for_id("FBtc0000150").unwrap().name(), "cell_line");
        assert_eq!(for_id("FBsn0000001").unwrap().name(), "strain");
        assert_eq!(for_id("FBlc0000001").unwrap().name(), "library");
        for (id, ty) in [
            ("FBcl0000001", "clone"),
            ("FBsf0000096789", "sequence_feature"),
            ("FBte0000001", "transposable_element"),
            ("FBch0000003", "chemical"),
            ("FBog0000245780", "ortholog"),
        ] {
            let r = for_id(id).unwrap();
            assert_eq!(r.name(), ty);
            assert!(r.default_sections().contains(&"relationships"));
        }
        for (id, ty) in [
            ("FBco0000001", "split_system_combination"),
            ("FBmc0000001", "engineered_plasmid"),
        ] {
            let r = for_id(id).unwrap();
            assert_eq!(r.name(), ty);
            assert!(
                r.default_sections().contains(&"components")
                    && !r.default_sections().contains(&"relationships")
            );
        }
        assert!(for_id("FBsn0000001").unwrap().optional_sections() == ["synonyms"]);
        let cv = for_id("GO:0007219").unwrap();
        assert_eq!(cv.name(), "cv_term");
        assert!(!cv.resolves_feature_id());
        assert!(for_id("FBgn0004647").unwrap().resolves_feature_id());
        assert!(for_id("x").is_none());
    }
}
