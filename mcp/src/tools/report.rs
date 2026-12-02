use crate::backends::cache::ResponseCache;
use crate::{
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, complete, cv_term_link, halve_largest_array, report_link},
    report::{
        cvterm::{canonical_term_id, parse_term_id},
        for_id, jbrowse_link, section_error,
    },
    server::FlyBaseServer,
    tools::resolve::{normalize_fb_prefix, resolve_ids},
};
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportParams {
    /// A FlyBase ID of a supported report type (see the tool description). Secondary and obsolete IDs are resolved first.
    pub id: String,
    /// Reference graphical_abstract returns image links from the release. Reference community_curation reads live public Fast-Track Your Paper picker status. Sections to return. Disease summaries on gene reports use disease_ribbon_all, disease_ribbon_infection, disease_ribbon_anatomical_entity, disease_ribbon_proliferation and disease_ribbon_other for native bin assignments, distinct term counts and descendant terms. For genes, representative_publications returns release-designated references in report order with one-based ranks. For genes, protein_domains pages every current transcript/product association and its protein-domain hits, including products with no hits. Gene and allele variant_consequences pairs each published VEP call with its transcript. Allele phenotypes link genotype and evidence. Library features, strains and cell_lines list directly associated records. Library relationships and deposited_files give related studies and directly attached files. Aberration named_breakpoints group Chado locations by breakpoint. On aberrations and constructs, associated_datasets gives each directly linked library and its roles. Gene-group members identify roles and supporting references. Omit for the type's default summary set. Pass list_options=true to see valid names.
    pub sections: Option<Vec<String>>,
    /// Max items per list section (default 25, max 100).
    pub limit_per_section: Option<u32>,
    /// Rows to skip when requesting one pageable section. Use the returned next_offset to continue.
    pub offset: Option<u32>,
    /// For a library (FBlc) features section, restrict members by their four-character FlyBase ID prefix, such as FBgn or FBsf. Applies before counting and paging.
    pub library_feature_class: Option<String>,
    /// If true, list the default, optional and pageable sections for this ID's type.
    pub list_options: Option<bool>,
}

#[tool_router(router = tool_router_report, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "get_report",
        description = "Return the data shown on a FlyBase report page for an ID. Supported: genes, alleles, insertions, constructs, experimental tools (FBto), transcripts, polypeptides, aberrations, balancers, stocks, references, gene groups, disease models, cell lines, strains, libraries, vocabulary terms (GO, FBbt, FBcv, FBdv, FBsv, DOID, SO, MI, FBbi, CHEBI), clones, sequence features, natural transposons, chemicals, ortholog genes, split system combinations, plasmids, molecular segments, images, physical interactions. Aberrations provide cited genes_affected relationships including explicit negative findings, and a separate genes_inferred_by_location section. Construct expression_images list linked Virtual Fly Brain images. Allele references list direct citations. For the website bibliography, including publications cited on allele properties, use batch_download in website_fields mode (FBal, PUBLICATIONS). A transcript can link to multiple proteins. Gene protein_domains lists every current pair, including products without matches. Domain positions belong to the FBpp on that row. The transcripts section shows one representative protein. Gene genetic_toolkit lists ranked alleles by category. Gene reports include curated expression with citations, classic FlyAtlas microarray and FlyAtlas2, Knoblich and modENCODE RNA-seq profiles, Fly Cell Atlas mean expression and percent expressing, and FlyAtlas2 and Lai microRNA expression, developmental proteome, expression and disease summary ribbons and the testis-specificity index. Use list_options=true to discover the default, optional and pageable sections. To retrieve a complete pageable list, request that section alone and pass the returned next_offset as offset until next_offset is null. For experimental tools, use the FBto ID. For other supported types, use resolve first if you only have a symbol."
    )]
    pub async fn get_report(
        &self,
        Parameters(p): Parameters<ReportParams>,
    ) -> Result<CallToolResult, ErrorData> {
        const T: &str = "get_report";
        let started = std::time::Instant::now();
        let res = async {
            if !p.list_options.unwrap_or(false)
                && p.sections
                    .as_ref()
                    .is_some_and(|s| s.iter().any(|v| v == "community_curation"))
            {
                return self.report_impl(p).await;
            }
            let key = ResponseCache::key(T, &p);
            self.caches
                .response
                .get_or_else(key, async { self.report_impl(p).await })
                .await
        }
        .await;
        Ok(complete(T, started, res))
    }

    /// Chado-backed report sections run concurrently on a single pooled connection.
    async fn report_impl(&self, p: ReportParams) -> ToolResult<CallToolResult> {
        const T: &str = "get_report";
        let input = normalize_fb_prefix(p.id.trim()).into_owned();
        let rt = for_id(&input).ok_or_else(|| ToolError::InvalidInput {
            tool: T,
            arg: "id",
            message: format!("'{input}' is not a FlyBase ID prefix this server knows"),
        })?;
        if p.list_options.unwrap_or(false) {
            return Ok(Envelope::new(T, &self.release)
                .summary(format!("{} report sections.", rt.name()))
                .field("type", json!(rt.name()))
                .field("default_sections", json!(rt.default_sections()))
                .field("optional_sections", json!(rt.optional_sections()))
                .field("pageable_sections", json!(rt.offset_sections()))
                .finish());
        }
        let valid: Vec<&str> = rt
            .default_sections()
            .iter()
            .chain(rt.optional_sections())
            .copied()
            .collect();
        let wanted: Vec<String> = match &p.sections {
            Some(s) if !s.is_empty() => s.clone(),
            _ => rt
                .default_sections()
                .iter()
                .map(|s| s.to_string())
                .collect(),
        };
        for w in &wanted {
            if !valid.contains(&w.as_str()) {
                return Err(ToolError::InvalidInput {
                    tool: T,
                    arg: "sections",
                    message: format!(
                        "unknown section '{w}' for {}; valid: {}",
                        rt.name(),
                        valid.join(", ")
                    ),
                });
            }
        }
        if let Some(class) = &p.library_feature_class
            && (rt.name() != "library"
                || !wanted.iter().any(|s| s == "features")
                || !matches!(class.as_bytes(), [b'F', b'B', b'a'..=b'z', b'a'..=b'z']))
        {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "library_feature_class",
                message: "request library features with a FlyBase ID prefix such as FBgn or FBsf"
                    .into(),
            });
        }
        let pageable = match wanted.as_slice() {
            [section] if rt.offset_sections().contains(&section.as_str()) => Some(section.as_str()),
            _ => None,
        };
        if p.offset.is_some() && pageable.is_none() {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "offset",
                message: if rt.offset_sections().is_empty() {
                    format!("{} reports have no pageable sections", rt.name())
                } else {
                    format!(
                        "request one of these sections alone when paging: {}",
                        rt.offset_sections().join(", ")
                    )
                },
            });
        }
        let database_permit = self.limits.light(T).await?;
        let (id, resolved_from) = if rt.resolves_feature_id() {
            // resolve_ids checks out and returns its own connection before ours is taken.
            let st = resolve_ids(&self.chado, T, std::slice::from_ref(&input))
                .await?
                .remove(0);
            let id = match st.status {
                "current" | "updated" => st.current_ids[0].clone(),
                "split" => {
                    return Err(ToolError::InvalidInput {
                        tool: T,
                        arg: "id",
                        message: format!(
                            "{input} was split into {}; pick one",
                            st.current_ids.join(", ")
                        ),
                    });
                }
                "obsolete" => {
                    return Err(ToolError::NotFound {
                        tool: T,
                        message: format!("{input} is obsolete with no replacement"),
                    });
                }
                _ => {
                    return Err(ToolError::NotFound {
                        tool: T,
                        message: format!("{input} is not a FlyBase ID; use resolve or search"),
                    });
                }
            };
            (id, (st.status == "updated").then(|| input.clone()))
        } else {
            (
                canonical_term_id(&input).unwrap_or_else(|| input.clone()),
                None,
            )
        };
        let limit = clamp_limit(p.limit_per_section);
        let mut ctx = self
            .report_context(T, id.clone(), limit, i64::from(p.offset.unwrap_or(0)))
            .await?;
        ctx.library_feature_class = p.library_feature_class;
        let resolved_from = resolved_from.or_else(|| (id != ctx.id).then_some(id));
        let id = ctx.id.clone();
        let live_status =
            rt.name() == "reference" && wanted.iter().any(|s| s == "community_curation");
        let futs = wanted
            .iter()
            .filter(|s| !(live_status && s.as_str() == "community_curation"))
            .map(|name| {
                let rt = &rt;
                let ctx = &ctx;
                async move { (name.clone(), rt.section(ctx, name).await) }
            });
        let (mut results, location) =
            futures::join!(futures::future::join_all(futs), rt.location(&ctx));
        let section_offset = ctx.offset;
        drop(ctx);
        drop(database_permit);
        if live_status {
            results.push((
                "community_curation".into(),
                async {
                    let _permit = self.limits.website(T).await?;
                    crate::report::reference::community::status(&id).await
                }
                .await,
            ));
        }
        let id = &id;
        // A section that fails with anything but NotFound becomes an error object so the rest of the report survives
        // (a timed-out optional section must not hide the identity). NotFound means the entity is missing from its
        // table, which is a whole-report answer.
        let mut sections = Map::new();
        let mut section_errors: Vec<String> = Vec::new();
        for (name, res) in results {
            match res {
                Ok(v) => {
                    sections.insert(name, v);
                }
                Err(e @ ToolError::NotFound { .. }) => return Err(e),
                Err(e) => {
                    tracing::warn!(tool = T, id = %id, section = %name, error = %e, "section failed");
                    crate::telemetry::record_report_section_error(rt.name(), &name, e.code());
                    sections.insert(name.clone(), section_error(&e));
                    section_errors.push(name);
                }
            }
        }
        let link = if parse_term_id(id).is_some() {
            cv_term_link(id)
        } else {
            report_link(id)
        };
        let mut env = Envelope::new(T, &self.release).link("report", link);
        match location {
            Ok(Some((chrom, fmin, fmax))) => {
                env = env.link("jbrowse", jbrowse_link(&chrom, fmin, fmax))
            }
            Ok(None) => {}
            Err(e) => {
                // The jbrowse link is not a section, but its failure is reported the same way so the caller can see it.
                tracing::warn!(tool = T, id = %id, error = %e, "location lookup failed; no jbrowse link");
                crate::telemetry::record_report_section_error(rt.name(), "jbrowse", e.code());
                sections.insert("jbrowse".into(), section_error(&e));
                section_errors.push("jbrowse".into());
            }
        }
        let ident = sections.get("identity").cloned().unwrap_or(Value::Null);
        let label = match (ident["symbol"].as_str(), ident["name"].as_str()) {
            (Some(s), Some(n)) => format!(" ({s}, {n})"),
            (Some(s), None) => format!(" ({s})"),
            _ => String::new(),
        };
        let summary = if section_errors.is_empty() {
            format!(
                "{} report for {id}{label}: sections {}.",
                rt.name(),
                wanted.join(", ")
            )
        } else {
            format!(
                "{} report for {id}{label}: sections {}. Failed sections: {} (see their error objects).",
                rt.name(),
                wanted.join(", "),
                section_errors.join(", ")
            )
        };
        if id.starts_with("FBal")
            && (sections.contains_key("identity") || sections.contains_key("references"))
        {
            env = env.field("reference_scope", json!({
                "paper_count": "Direct citations classified as papers.",
                "references": "Directly linked publications of all types.",
                "website_bibliography": {"tool": "batch_download", "arguments": {
                    "mode": "website_fields", "record_class": "FBal", "fields": ["PUBLICATIONS"], "ids": [id]
                }}
            }));
        }
        env = env
            .summary(summary)
            .field("id", json!(id))
            .field("type", json!(rt.name()))
            .field("sections", Value::Object(sections));
        if !section_errors.is_empty() {
            env = env.field("section_errors", json!(section_errors));
        }
        if let Some(from) = resolved_from {
            env = env.field("resolved_from", json!(from));
        }
        env.finish_with_truncation(|body| {
            shrink_report(body, pageable, rt.offset_sections(), section_offset)
        })
    }
}

fn shrink_report(
    body: &mut Value,
    pageable: Option<&str>,
    offset_sections: &[&str],
    offset: i64,
) -> ToolResult<bool> {
    // Nested arrays are part of the row. Removing their elements would make the
    // missing evidence unreachable from the next offset.
    if let Some(name) = pageable
        && let Some(items) = body["sections"][name]
            .get_mut("items")
            .and_then(Value::as_array_mut)
    {
        if items.len() < 2 {
            return Err(ToolError::LimitExceeded {
                tool: "get_report",
                message: if items.is_empty() {
                    format!("empty {name} page at offset {offset} exceeds the response size limit")
                } else {
                    format!(
                        "one complete {name} row at offset {offset} exceeds the response size limit"
                    )
                },
            });
        }
        items.truncate(items.len() / 2);
    } else if let Some(sections) = body.get_mut("sections").and_then(Value::as_object_mut)
        && sections.iter().any(|(name, page)| {
            offset_sections.contains(&name.as_str()) && page["items"].is_array()
        })
    {
        // In mixed reports, preserve nested evidence and dataset metadata.
        // Each pageable section can be resumed separately, even from offset zero.
        let largest = sections
            .iter_mut()
            .filter(|(name, _)| offset_sections.contains(&name.as_str()))
            .filter_map(|(_, page)| page.get_mut("items")?.as_array_mut())
            .filter(|items| !items.is_empty())
            .max_by_key(|items| items.len());
        if let Some(items) = largest {
            items.truncate(items.len() / 2);
        } else if !sections.iter_mut().any(|(name, value)| {
            !offset_sections.contains(&name.as_str()) && halve_largest_array(value)
        }) {
            return Err(ToolError::LimitExceeded {
                tool: "get_report",
                message: "report exceeds the response size limit; request fewer sections".into(),
            });
        }
    } else if !halve_largest_array(body) {
        return Ok(false);
    }
    repair_pages(body, offset_sections, offset);
    Ok(true)
}

fn repair_pages(body: &mut Value, offset_sections: &[&str], offset: i64) {
    let Some(sections) = body["sections"].as_object_mut() else {
        return;
    };
    for (name, page) in sections {
        if let Some(items) = page["items"].as_array()
            && let Some(count) = page["count_shown"].as_u64()
            && page["has_more"].is_boolean()
            && items.len() as u64 != count
        {
            let shown = items.len();
            page["count_shown"] = json!(shown);
            page["has_more"] = json!(true);
            if offset_sections.contains(&name.as_str()) {
                page["next_offset"] = json!(offset + shown as i64);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::report::{PREFIX_LABELS, for_id};
    use crate::server::FlyBaseServer;

    #[test]
    fn byte_limited_reference_page_continues_after_last_returned_row() {
        use serde_json::json;
        let items = vec![json!({"id":"FBrf0000001","citation":"x".repeat(50_000)}); 10];
        let result = crate::output::Envelope::new("get_report", "test")
            .field("sections", json!({"references":{"items":items,"count_shown":10,"has_more":false,"next_offset":null}}))
            .finish_with_truncation(|body| super::shrink_report(body, Some("references"), &["references"], 20)).unwrap();
        let body = result.structured_content.unwrap();
        let page = &body["sections"]["references"];
        let shown = page["items"].as_array().unwrap().len();
        assert!(shown > 0 && shown < 10);
        assert_eq!(page["count_shown"], shown);
        assert_eq!(page["has_more"], true);
        assert_eq!(page["next_offset"], 20 + shown);
    }

    #[test]
    fn whole_rows_survive_paging_under_the_byte_limit() {
        use crate::limits::MAX_JSON_BYTES;
        use serde_json::json;
        let evidence = vec!["a".repeat(10_000); 10];
        let rows: Vec<_> = (0..4)
            .map(|i| json!({"id": i, "reference_ids": evidence}))
            .collect();
        let page = |rows: &[serde_json::Value], offset: i64| {
            crate::output::Envelope::new("get_report", "test")
                .field("sections", json!({"constructs":{"items":rows,"count_shown":rows.len(),"has_more":false,"next_offset":null},"jbrowse":{"error":"backend_unavailable"}}))
                .finish_with_truncation(|body| super::shrink_report(body, Some("constructs"), &["constructs"], offset))
        };
        let first = page(&rows, 0).unwrap().structured_content.unwrap();
        assert!(serde_json::to_vec(&first).unwrap().len() <= MAX_JSON_BYTES);
        assert_eq!(first["sections"]["constructs"]["items"], json!(rows[..2]));
        assert_eq!(first["sections"]["constructs"]["next_offset"], 2);
        assert_eq!(first["sections"]["constructs"]["count_shown"], 2);
        assert_eq!(first["sections"]["constructs"]["has_more"], true);
        assert_eq!(first["truncated"], true);
        let last = page(&rows[2..], 2).unwrap().structured_content.unwrap();
        assert_eq!(last["sections"]["constructs"]["items"], json!(rows[2..]));
        assert!(last["sections"]["constructs"]["next_offset"].is_null());
        let oversized = json!({"reference_ids": vec!["x".repeat(10_000); 30]});
        let error = page(&[oversized, rows[0].clone()], 1).unwrap_err();
        assert_eq!(error.code(), "limit_exceeded");
        assert!(
            error
                .to_string()
                .contains("one complete constructs row at offset 1")
        );
    }

    #[test]
    fn mixed_expression_pages_keep_all_evidence_on_each_returned_row() {
        use serde_json::json;
        let evidence = vec!["x".repeat(8000); 12];
        let rows = vec![json!({"references": evidence}); 3];
        let result = crate::output::Envelope::new("get_report", "test")
            .field(
                "sections",
                json!({"identity":{"symbol":"N"}, "expression":{
                "items":rows, "count_shown":3,"has_more":false,"next_offset":null}}),
            )
            .finish_with_truncation(|body| super::shrink_report(body, None, &["expression"], 0))
            .unwrap();
        let body = result.structured_content.unwrap();
        assert_eq!(body["sections"]["identity"]["symbol"], "N");
        assert_eq!(body["sections"]["expression"]["items"], json!(rows[..1]));
        assert_eq!(body["sections"]["expression"]["next_offset"], 1);
    }

    #[test]
    fn mixed_report_rejects_indivisible_profile_metadata_over_budget() {
        let result = crate::output::Envelope::new("get_report", "test")
            .field("sections", serde_json::json!({
                "identity": {"symbol": "N"},
                "flyatlas2": {"items": [], "count_shown": 0, "has_more": false,
                    "next_offset": null, "pairs": ["x".repeat(crate::limits::MAX_JSON_BYTES), "y"]}
            }))
            .finish_with_truncation(|body| super::shrink_report(body, None, &["flyatlas2"], 0));
        assert_eq!(result.unwrap_err().code(), "limit_exceeded");
    }

    #[test]
    fn byte_limited_first_page_reports_the_rows_returned() {
        use serde_json::json;
        let items = vec![json!({"id":"FBto0000001","symbol":"x".repeat(50_000)}); 10];
        let result = crate::output::Envelope::new("get_report", "test")
            .field(
                "sections",
                json!({"related_tools": {"items": items, "count_shown": 10, "has_more": false}, "references": {"items": [], "count_shown": 0, "has_more": false, "next_offset": null}}),
            )
            .finish_with_truncation(|body| super::shrink_report(body, None, &["references"], 0))
            .unwrap();
        let body = result.structured_content.unwrap();
        let page = &body["sections"]["related_tools"];
        let shown = page["items"].as_array().unwrap().len();
        assert!(shown > 0 && shown < 10);
        assert_eq!(page["count_shown"], shown);
        assert_eq!(page["has_more"], true);
        assert!(page.get("next_offset").is_none());
    }

    #[test]
    fn pageable_sections_belong_to_the_report_and_are_unique() {
        for (prefix, _) in PREFIX_LABELS {
            let suffix = if prefix.contains(':') {
                "000001"
            } else {
                "0000001"
            };
            let Some(report) = for_id(&format!("{prefix}{suffix}")) else {
                continue;
            };
            let pageable = report.offset_sections();
            for (index, section) in pageable.iter().enumerate() {
                assert!(
                    !pageable[..index].contains(section),
                    "{prefix} repeats {section}"
                );
                assert!(
                    report.default_sections().contains(section)
                        || report.optional_sections().contains(section),
                    "{prefix} lacks {section}"
                );
            }
        }
    }

    /// The description names a type exactly when `for_id` dispatches its prefix (Plan 1 deferred minor).
    #[test]
    fn description_lists_exactly_the_implemented_types() {
        let tools = FlyBaseServer::all_tool_routers().list_all();
        let t = tools
            .iter()
            .find(|t| t.name == "get_report")
            .expect("get_report registered");
        let desc = t.description.as_deref().unwrap_or("");
        for (prefix, label) in PREFIX_LABELS {
            let suffix = if prefix.contains(':') {
                "000001"
            } else {
                "0000001"
            };
            let implemented = for_id(&format!("{prefix}{suffix}")).is_some();
            assert_eq!(
                desc.contains(label),
                implemented,
                "description must mention '{label}' iff {prefix} is implemented"
            );
        }
    }
}
