use crate::backends::cache::ResponseCache;
use crate::{
    backends::{
        chado::Chado,
        cyto_catalog::{CytoCatalog, CytoRow},
    },
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, complete},
    report::{jbrowse_link, strip_markup},
    server::FlyBaseServer,
    tools::{
        map::{FeatureType, MAX_COORD, Range, feature_row, overlaps},
        search::MAX_OFFSET,
        sequence::MAX_REGION,
    },
};
use deadpool_postgres::Transaction;
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CytoParams {
    /// Band (91A1), subdivision (91A), division (91), band range (91A1-91B2), or genomic range (3R:18268611..18297020).
    pub location: String,
    /// Feature types to return (default gene, insertion).
    pub feature_types: Option<Vec<FeatureType>>,
    /// Include aberrations (default true).
    pub include_aberrations: Option<bool>,
    /// Keep partial overlaps (default true; required to retain legacy reversed-endpoint mappings).
    pub include_partial: Option<bool>,
    /// Page size (default 25, max 100).
    pub limit: Option<u32>,
    /// Omit for standard overlap search; set cytology, sequence, or both for the release CytoSearch catalog.
    pub mapping_source: Option<MappingSource>,
    /// Band names with mapping_source only: chado (default) or website band estimate.
    pub band_source: Option<BandSource>,
    /// Native mapping classes (mapping_source only).
    pub mapping_classes: Option<Vec<MappingClass>>,
    /// Include curated cytology mapping_evidence notes in catalog mode (default false).
    pub include_mapping_evidence: Option<bool>,
    /// Rows to skip (follow next_offset in catalog mode).
    pub offset: Option<u32>,
}

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MappingSource {
    Cytology,
    Sequence,
    Both,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BandSource {
    #[default]
    Chado,
    Website,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MappingClass {
    Gene,
    Insertion,
    DeletedSegment,
    DuplicatedSegment,
    InversionBreakpoint,
    TranslocationOrTranspositionBreakpoint,
    OtherBreakpoint,
}

fn native_class(value: &str) -> Option<MappingClass> {
    use MappingClass::*;
    Some(match value {
        "gene" | "tRNA" | "ncRNA" | "snRNA" | "snoRNA" | "miRNA" | "rRNA" | "cytogene" => Gene,
        "transposable_element_insertion_site" | "transposable_element" | "cytoins" => Insertion,
        "deleted_segment" | "cytodeleted_segment" => DeletedSegment,
        "duplicated_segment" | "cytoduplicated_segment" => DuplicatedSegment,
        "cytobreakpoint_inv" => InversionBreakpoint,
        "cytobreakpoint_ttp" => TranslocationOrTranspositionBreakpoint,
        "cytobreakpoint_other" => OtherBreakpoint,
        _ => return None,
    })
}

fn native_selected(
    native: &str,
    source: MappingSource,
    classes: &[MappingClass],
    include_aberrations: bool,
) -> bool {
    let Some(class) = native_class(native) else {
        return false;
    };
    let cytology = native.starts_with("cyto");
    let matches_source = match source {
        MappingSource::Cytology => cytology,
        MappingSource::Sequence => !cytology,
        MappingSource::Both => true,
    };
    matches_source
        && (classes.is_empty() || classes.contains(&class))
        && (include_aberrations || matches!(class, MappingClass::Gene | MappingClass::Insertion))
}

fn native_overlap(row: &CytoRow<'_>, start: i64, end: i64) -> Option<&'static str> {
    let (left, right) = row.coordinates?;
    Some(if left >= start && right <= end {
        "within"
    } else if left <= start && right >= end {
        "contains"
    } else {
        "partial"
    })
}

// Keep each row and its evidence intact when the response budget shortens a page.
fn shrink_mapping_page(body: &mut Value, offset: i64) -> ToolResult<bool> {
    let rows = body["rows"].as_array_mut().expect("mapping page rows");
    if rows.len() <= 1 {
        let message = match rows.first().and_then(|row| row["id"].as_str()) {
            Some(id) => format!(
                "mapping {id} at offset {offset} or its band metadata exceeds the response size limit. Consult FlyBase CytoSearch for the missing mapping. To continue after it, use offset {}.",
                offset + 1
            ),
            None => "band metadata exceeds the response size limit; retry using the resolved sequence range".into(),
        };
        return Err(ToolError::LimitExceeded {
            tool: "cytosearch",
            message,
        });
    }
    let retained = rows.len().div_ceil(2);
    rows.truncate(retained);
    body["next_offset"] = json!(offset + retained as i64);
    Ok(true)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Loc {
    Band(String),
    BandRange(String, String),
    Range {
        chromosome: String,
        start: u64,
        end: u64,
    },
}

/// Parse the location argument. Bands are `<division><letter>?<number>?` with the letter upper-cased.
pub fn parse_location(s: &str) -> Result<Loc, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("location is empty".into());
    }
    if let Some((chrom, rest)) = s.split_once(':') {
        let (a, b) = rest
            .split_once("..")
            .ok_or_else(|| format!("location '{s}' must look like 3R:18268611..18297020"))?;
        let start: u64 = a
            .trim()
            .replace(',', "")
            .parse()
            .map_err(|_| format!("location '{s}': start is not a number"))?;
        let end: u64 = b
            .trim()
            .replace(',', "")
            .parse()
            .map_err(|_| format!("location '{s}': end is not a number"))?;
        if !matches!(chrom, "X" | "Y" | "2L" | "2R" | "3L" | "3R" | "4") {
            return Err(format!(
                "location '{s}': chromosome arm must be one of X, Y, 2L, 2R, 3L, 3R, 4"
            ));
        }
        if start == 0 || end < start || end > MAX_COORD {
            return Err(format!(
                "location '{s}': end must be >= start, start >= 1, and end at most {MAX_COORD}"
            ));
        }
        return Ok(Loc::Range {
            chromosome: chrom.to_string(),
            start,
            end,
        });
    }
    let band = |b: &str| -> Result<String, String> {
        let b = b.trim().to_ascii_uppercase();
        let digits = b.bytes().take_while(u8::is_ascii_digit).count();
        let rest = &b[digits..];
        let ok = (1..=3).contains(&digits)
            && (rest.is_empty()
                || ((b'A'..=b'H').contains(&rest.as_bytes()[0])
                    && rest[1..].bytes().all(|c| c.is_ascii_digit())
                    && rest.len() <= 3));
        if ok {
            Ok(b)
        } else {
            Err(format!(
                "location '{s}': '{b}' is not a band such as 91A1, 91A, or 91"
            ))
        }
    };
    match s.split_once('-') {
        None => Ok(Loc::Band(band(s)?)),
        Some((a, b)) => Ok(Loc::BandRange(band(a)?, band(b)?)),
    }
}

struct Band {
    band: String,
    level: String,
    arm: String,
    fmin: i64,
    fmax: i64,
}

async fn band(tx: &Transaction<'_>, t: &'static str, name: &str) -> ToolResult<Band> {
    let rows = Chado::query_tx(tx, t, "cyto/band", &[&name]).await?;
    let r = rows.first().ok_or_else(|| ToolError::NotFound {
        tool: t,
        message: format!("no cytological band named '{name}' in the D. melanogaster map"),
    })?;
    Ok(Band {
        band: r.get("band"),
        level: r.get("level"),
        arm: r.get("arm"),
        fmin: i64::from(r.get::<_, i32>("fmin")),
        fmax: i64::from(r.get::<_, i32>("fmax")),
    })
}

fn website_range(catalog: &CytoCatalog, location: Loc) -> ToolResult<(Range, Vec<Band>)> {
    const T: &str = "cytosearch";
    let find_band = |name: &str| {
        catalog
            .website_band(name)
            .ok_or_else(|| ToolError::NotFound {
                tool: T,
                message: format!("no polytene band or grouping named '{name}' in the website map"),
            })
    };
    let projected = match location {
        Loc::Band(name) => {
            let window = find_band(&name)?;
            vec![(name, window)]
        }
        Loc::BandRange(first, last) => {
            let (start, end) = (find_band(&first)?, find_band(&last)?);
            if !start.precedes(end) {
                return Err(ToolError::InvalidInput {
                    tool: T,
                    arg: "location",
                    message: format!(
                        "{first}-{last} must be a forward band range on one chromosome arm"
                    ),
                });
            }
            vec![(first, start), (last, end)]
        }
        Loc::Range { .. } => {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "band_source",
                message: "band_source requires a band name or band range".into(),
            });
        }
    };
    let bands: Vec<_> = projected
        .into_iter()
        .map(|(band, window)| Band {
            band,
            level: window.level.into(),
            arm: window.arm.into(),
            fmin: window.start - 1,
            fmax: window.end,
        })
        .collect();
    let range = Range {
        species: "Dmel".into(),
        chromosome: bands[0].arm.clone(),
        fmin: bands[0].fmin,
        fmax: bands[bands.len() - 1].fmax,
    };
    Ok((range, bands))
}

fn check_standard_width(
    tool: &'static str,
    location: &str,
    range: &Range,
    catalog: Option<&CytoCatalog>,
) -> ToolResult<()> {
    if range.fmax - range.fmin > MAX_REGION as i64 * 4 {
        let mapping_advice = if catalog.is_some_and(|c| c.supports(&range.chromosome)) {
            " For release mappings, repeat the full range with mapping_source=both and page with next_offset. Splitting can miss legacy mappings with reversed endpoints. For stock-filtered mapping results within the website's supported ranges, use FlyBase CytoSearch."
        } else {
            ""
        };
        return Err(ToolError::LimitExceeded {
            tool,
            message: format!(
                "{location} spans {} bp; standard CytoSearch supports up to 2,000,000 bp. For standard features, search smaller windows.{mapping_advice} For a known feature ID, use convert_records with target_class=FBst to find its stocks.",
                range.fmax - range.fmin
            ),
        });
    }
    Ok(())
}

#[tool_router(router = tool_router_cyto, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "cytosearch",
        description = "Find D. melanogaster genes, insertions, features, and aberrations in a cytological band (91A1, 91A, 91), band range (91A1-91B2), or genomic range (3R:18268611..18297020). Standard mode (max 2 Mb, offset+limit <= 10,000) returns Chado sequence features and estimated aberration spans. Set mapping_source=cytology|sequence|both for full-arm release CytoSearch catalog rows (optional mapping_classes, band_source=website, include_mapping_evidence=true, paged via next_offset)."
    )]
    pub async fn cytosearch(
        &self,
        Parameters(p): Parameters<CytoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        const T: &str = "cytosearch";
        let started = std::time::Instant::now();
        let res = async {
            let key = ResponseCache::key(T, &p);
            self.caches
                .response
                .get_or_else(key, async {
                    let _permit = self.limits.heavy(T).await?;
                    self.cyto_impl(p).await
                })
                .await
        }
        .await;
        Ok(complete(T, started, res))
    }

    /// Everything runs inside one heavy transaction: band lookups, the overlap query, and the aberration query.
    async fn cyto_impl(&self, p: CytoParams) -> ToolResult<CallToolResult> {
        const T: &str = "cytosearch";
        let loc = parse_location(&p.location).map_err(|m| ToolError::InvalidInput {
            tool: T,
            arg: "location",
            message: m,
        })?;
        let limit = clamp_limit(p.limit);
        let offset = i64::from(p.offset.unwrap_or(0));
        if p.mapping_source.is_none() && offset + limit > MAX_OFFSET {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "offset",
                message: format!("offset + limit may not exceed {MAX_OFFSET}"),
            });
        }
        if p.mapping_source.is_some() && p.feature_types.is_some() {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "feature_types",
                message: "use mapping_classes with mapping_source".into(),
            });
        }
        if p.mapping_source.is_none() && p.mapping_classes.is_some() {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "mapping_classes",
                message: "mapping_classes requires mapping_source".into(),
            });
        }
        if p.mapping_source.is_none() && p.include_mapping_evidence.is_some() {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "include_mapping_evidence",
                message: "include_mapping_evidence requires mapping_source".into(),
            });
        }
        if p.band_source.is_some()
            && (p.mapping_source.is_none() || matches!(loc, Loc::Range { .. }))
        {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "band_source",
                message: "band_source requires mapping_source and a band name or band range".into(),
            });
        }
        let band_source = p.band_source.unwrap_or_default();
        let types = p
            .feature_types
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| vec![FeatureType::Gene, FeatureType::Insertion]);
        let so_types = FeatureType::so_names(&types);
        let fetch = limit + 1;
        let include_partial = p.include_partial.unwrap_or(true);
        let include_aberrations = p.include_aberrations.unwrap_or(true);
        let location = p.location.trim().to_string();
        let (range, bands, rows, ab_rows) = if band_source == BandSource::Website {
            let catalog = self
                .cyto_catalog
                .as_ref()
                .filter(|catalog| catalog.has_website_bands())
                .ok_or_else(|| ToolError::BackendUnavailable {
                    tool: T,
                    message: format!(
                        "website cytology band map is unavailable for {}",
                        self.release
                    ),
                })?;
            let (range, bands) = website_range(catalog, loc)?;
            (range, bands, Vec::new(), Vec::new())
        } else {
            self
            .chado
            .heavy(T, async |tx| {
                let (range, bands): (Range, Vec<Band>) = match loc {
                    Loc::Range {
                        chromosome,
                        start,
                        end,
                    } => (
                        Range {
                            species: "Dmel".into(),
                            chromosome,
                            fmin: start as i64 - 1,
                            fmax: end as i64,
                        },
                        Vec::new(),
                    ),
                    Loc::Band(b) => {
                        let b = band(tx, T, &b).await?;
                        (
                            Range {
                                species: "Dmel".into(),
                                chromosome: b.arm.clone(),
                                fmin: b.fmin,
                                fmax: b.fmax,
                            },
                            vec![b],
                        )
                    }
                    Loc::BandRange(a, b) => {
                        let (a, b) = (band(tx, T, &a).await?, band(tx, T, &b).await?);
                        if a.arm != b.arm {
                            return Err(ToolError::InvalidInput {
                                tool: T,
                                arg: "location",
                                message: format!(
                                    "{} is on {} but {} is on {}; a band range must stay on one arm",
                                    a.band, a.arm, b.band, b.arm
                                ),
                            });
                        }
                        let (fmin, fmax) = (a.fmin.min(b.fmin), a.fmax.max(b.fmax));
                        (
                            Range {
                                species: "Dmel".into(),
                                chromosome: a.arm.clone(),
                                fmin,
                                fmax,
                            },
                            vec![a, b],
                        )
                    }
                };
                if p.mapping_source.is_some() {
                    return Ok((range, bands, Vec::new(), Vec::new()));
                }
                check_standard_width(T, &location, &range, self.cyto_catalog.as_deref())?;
                let rows = overlaps(tx, T, &range, &so_types, fetch, offset).await?;
                let ab_rows = if include_aberrations {
                    Chado::query_tx(
                        tx,
                        T,
                        "cyto/aberrations",
                        &[
                            &range.chromosome,
                            &(range.fmin as i32),
                            &(range.fmax as i32),
                            &fetch,
                            &offset,
                        ],
                    )
                    .await?
                } else {
                    Vec::new()
                };
                Ok((range, bands, rows, ab_rows))
            })
            .await?
        };
        let resolved = json!({
            "chromosome": range.chromosome, "start": range.fmin + 1, "end": range.fmax,
            "bands": bands.iter().map(|b| json!({"band": b.band, "level": b.level, "start": b.fmin + 1, "end": b.fmax})).collect::<Vec<_>>(),
        });
        if let Some(source) = p.mapping_source {
            let catalog =
                self.cyto_catalog
                    .as_ref()
                    .ok_or_else(|| ToolError::BackendUnavailable {
                        tool: T,
                        message: format!(
                            "CytoSearch mapping data is unavailable for {}",
                            self.release
                        ),
                    })?;
            if !catalog.supports(&range.chromosome) {
                return Err(ToolError::InvalidInput {
                    tool: T,
                    arg: "location",
                    message: format!(
                        "the release CytoSearch mapping catalog does not cover {}",
                        range.chromosome
                    ),
                });
            }
            let classes = p.mapping_classes.as_deref().unwrap_or_default();
            let (start, end) = (range.fmin + 1, range.fmax);
            let mut rows: Vec<_> = catalog
                .scan(&range.chromosome, start, end, |native| {
                    native_selected(native, source, classes, include_aberrations)
                })
                .filter(|row| {
                    include_partial
                        || matches!(native_overlap(row, start, end), Some("within" | "contains"))
                })
                .skip(offset as usize)
                .take(fetch as usize)
                .collect();
            let next_offset = (rows.len() as i64 > limit).then_some(offset + limit);
            rows.truncate(limit as usize);
            let include_evidence = p.include_mapping_evidence.unwrap_or(false);
            let evidence_ids: Vec<_> = if include_evidence {
                rows.iter()
                    .filter(|r| r.native_type.starts_with("cyto"))
                    .map(|r| r.id.to_owned())
                    .collect()
            } else {
                Vec::new()
            };
            let mut evidence = HashMap::<String, Vec<Value>>::new();
            if !evidence_ids.is_empty() {
                let entries = self
                    .chado
                    .query(T, "cyto/mapping_evidence", &[&evidence_ids])
                    .await?;
                for entry in entries {
                    evidence.entry(entry.get("id")).or_default().push(json!({
                        "property": entry.get::<_, String>("property"),
                        "text": entry.get::<_, Option<String>>("value").map(|s| strip_markup(&s)),
                        "references": entry.get::<_, Vec<String>>("references"),
                    }));
                }
            }
            let rows: Vec<_> = rows
                .iter()
                .map(|row| {
                    let cytology = row.native_type.starts_with("cyto");
                    let mut m = serde_json::Map::new();
                    m.insert("id".into(), json!(row.id));
                    m.insert("symbol".into(), json!(row.symbol));
                    m.insert("mapping_class".into(), json!(native_class(row.native_type)));
                    m.insert(
                        "mapping_source".into(),
                        json!(if cytology { "cytology" } else { "sequence" }),
                    );
                    m.insert("native_type".into(), json!(row.native_type));
                    if !row.cytology.is_empty() {
                        m.insert("cytological_location".into(), json!(row.cytology));
                    }
                    if !row.native_location.is_empty() {
                        m.insert("native_location".into(), json!(row.native_location));
                    }
                    if let Some((s, e)) = row.coordinates {
                        m.insert("start".into(), json!(s));
                        m.insert("end".into(), json!(e));
                    }
                    m.insert(
                        "coordinate_basis".into(),
                        json!(if cytology {
                            "estimated_from_cytology"
                        } else {
                            "sequence_mapped"
                        }),
                    );
                    if let Some(ov) = native_overlap(row, start, end) {
                        m.insert("overlap".into(), json!(ov));
                    }
                    if include_evidence && cytology {
                        m.insert(
                            "mapping_evidence".into(),
                            json!(evidence.get(row.id).map(Vec::as_slice).unwrap_or_default()),
                        );
                    }
                    Value::Object(m)
                })
                .collect();
            let env = Envelope::new(T, &self.release)
                .summary(format!(
                    "Release mappings for {location} ({}:{start}..{end}).",
                    range.chromosome
                ))
                .link("cytosearch", "https://flybase.org/cytosearch".into())
                .link(
                    "jbrowse",
                    jbrowse_link(&range.chromosome, range.fmin, range.fmax),
                )
                .field("resolved", resolved)
                .field(
                    "query_coordinate_basis",
                    json!(if bands.is_empty() {
                        "sequence_query"
                    } else {
                        "estimated_band_projection"
                    }),
                )
                .field("mapping_source", json!(source))
                .field("rows", json!(rows))
                .field("offset", json!(offset))
                .field("next_offset", json!(next_offset));
            let env = if bands.is_empty() {
                env
            } else {
                env.field("band_source", json!(band_source))
            };
            return env.finish_with_truncation(|body| shrink_mapping_page(body, offset));
        }
        // Partial hits are filtered after the fetch, so a page may come back short when they are excluded; has_more still tells the caller to continue.
        let has_more = rows.len() as i64 > limit;
        let features: Vec<Value> = rows
            .iter()
            .take(limit as usize)
            .map(feature_row)
            .filter(|f| include_partial || f["overlap"] != "partial")
            .collect();
        let (aberrations, ab_more) = if include_aberrations {
            let rows = ab_rows;
            let more = rows.len() as i64 > limit;
            let list: Vec<Value> = rows
                .iter()
                .take(limit as usize)
                .map(|r| {
                    let id: String = r.get("id");
                    json!({"id": id, "symbol": r.get::<_, Option<String>>("symbol"), "start": r.get::<_, i32>("fmin") + 1, "end": r.get::<_, i32>("fmax"), "overlap": r.get::<_, String>("overlap")})
                })
                .filter(|a| include_partial || a["overlap"] != "partial")
                .collect();
            (list, more)
        } else {
            (Vec::new(), false)
        };
        let summary = format!(
            "{} resolves to {}:{}..{}: {} feature(s){} and {} aberration(s){}.",
            p.location.trim(),
            range.chromosome,
            range.fmin + 1,
            range.fmax,
            features.len(),
            if has_more { " (more with offset)" } else { "" },
            aberrations.len(),
            if ab_more { " (more with offset)" } else { "" }
        );
        Ok(Envelope::new(T, &self.release)
            .summary(summary)
            .link(
                "jbrowse",
                jbrowse_link(&range.chromosome, range.fmin, range.fmax),
            )
            .field("resolved", resolved)
            .field("features", json!(features))
            .field("has_more", json!(has_more))
            .field("aberrations", json!(aberrations))
            .field("aberrations_has_more", json!(ab_more))
            .field("offset", json!(offset))
            .finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortened_mapping_pages_resume_after_the_last_intact_row() {
        let evidence =
            json!({"references": ["FBrf1"], "text": "A".repeat(crate::limits::MAX_JSON_BYTES / 3)});
        let row = json!({"id": "FBab0007188", "mapping_evidence": [evidence]});
        let result = Envelope::new("cytosearch", "FB_TEST")
            .field("rows", json!([row, row, row]))
            .field("next_offset", Value::Null)
            .finish_with_truncation(|body| shrink_mapping_page(body, 10_000))
            .unwrap();
        let body = crate::output::result_json(&result).unwrap();
        assert_eq!(body["truncated"], true);
        assert_eq!(body["rows"], json!([row, row]));
        assert_eq!(body["next_offset"], 10_002);

        let mut single_row = json!({"rows": [row]});
        assert!(shrink_mapping_page(&mut single_row, 10_000).is_err());
    }

    #[test]
    fn locations_parse() {
        assert_eq!(parse_location("91A1"), Ok(Loc::Band("91A1".into())));
        assert_eq!(parse_location(" 91a "), Ok(Loc::Band("91A".into())));
        assert_eq!(parse_location("91"), Ok(Loc::Band("91".into())));
        assert_eq!(
            parse_location("91A1-91B2"),
            Ok(Loc::BandRange("91A1".into(), "91B2".into()))
        );
        assert_eq!(
            parse_location("3R:18268611..18297020"),
            Ok(Loc::Range {
                chromosome: "3R".into(),
                start: 18268611,
                end: 18297020
            })
        );
        for bad in [
            "",
            "91Z",
            "91A1-",
            "3R:5..1",
            "chr3R:1..2",
            "91A12345",
            "A1",
            "3R:1-2",
            "3R:1..99999999999",
        ] {
            assert!(parse_location(bad).is_err(), "{bad}");
        }
    }
}
