//! Search the coordinated fields of the FlyBase expression and phenotype forms.
use super::{HitList, QuickMode, QuickParams, TOOL, html_body, invalid, unavailable};
use crate::{
    backends::website,
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::Envelope,
    server::FlyBaseServer,
};
use moka::future::Cache;
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

const FORM_URL: &str = "https://flybase.org/cgi-bin/exprsearch.pl";
const MAX_MATCHES: usize = 100_000;

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Criteria {
    Expression(Expression),
    Phenotype(Phenotype),
}

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
/// Find genes using fields of the same curated expression annotation, across species.
pub struct Expression {
    /// Developmental stage name or ontology ID.
    stage: Option<String>,
    /// Qualifier on the developmental stage.
    stage_qualifier: Option<String>,
    /// Anatomy term or cell type name or ID.
    anatomy: Option<String>,
    /// Qualifier on the anatomy or cell type.
    anatomy_qualifier: Option<String>,
    /// GO cellular component name or ID.
    cellular_component: Option<String>,
    /// Qualifier on the subcellular location.
    cellular_component_qualifier: Option<String>,
}

#[derive(Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
/// Find Dmel alleles matching the supplied class and affected-anatomy groups.
pub struct Phenotype {
    /// Phenotypic class, such as lethal.
    phenotype_class: Option<String>,
    /// First class refinement, such as recessive.
    class_refinement: Option<String>,
    /// Additional class refinement from the website form.
    class_refinement_qualifier: Option<String>,
    /// Affected tissue or cell type.
    affected_anatomy: Option<String>,
    /// First qualifier for the affected tissue or cell type.
    anatomy_refinement: Option<String>,
    /// Additional qualifier for the affected tissue or cell type.
    anatomy_refinement_qualifier: Option<String>,
}

impl Expression {
    pub(super) fn driver_inputs(&self) -> [(&'static str, &Option<String>); 6] {
        [
            ("stage", &self.stage),
            ("stageq", &self.stage_qualifier),
            ("anatomy", &self.anatomy),
            ("anatomyq", &self.anatomy_qualifier),
            ("subcellular", &self.cellular_component),
            ("subcellularq", &self.cellular_component_qualifier),
        ]
    }
}

type Fields = Vec<(&'static str, String)>;
type Membership = Arc<Vec<String>>;
static RESULTS: LazyLock<Cache<(String, Fields), Membership>> = LazyLock::new(|| {
    Cache::builder()
        .max_capacity(16 * 1024 * 1024)
        .weigher(|key: &(String, Fields), ids: &Membership| {
            (1024 + key.1.iter().map(|(_, v)| v.len() + 48).sum::<usize>() + ids.len() * 48) as u32
        })
        .time_to_live(Duration::from_secs(120))
        .build()
});

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Gene,
    Allele,
}

impl Class {
    fn prefix(self) -> &'static str {
        match self {
            Self::Gene => "FBgn",
            Self::Allele => "FBal",
        }
    }
}

fn fields(p: &QuickParams) -> ToolResult<(Class, Fields)> {
    if p.query.is_some()
        || p.record_class.is_some()
        || p.result_classes.is_some()
        || p.species_categories.is_some()
        || p.has_reference_fields()
    {
        return Err(invalid(
            "mode",
            "use criteria, offset and limit for curated annotation searches",
        ));
    }
    let (class, tab, db, caller, values) = match (p.mode, &p.criteria) {
        (QuickMode::CuratedExpression, Some(Criteria::Expression(e))) => (
            Class::Gene,
            "expression_tab",
            "fbex",
            "EX",
            [
                ("STAGE", &e.stage),
                ("STAGE_QUALIFIER", &e.stage_qualifier),
                ("ANATOMY", &e.anatomy),
                ("ANATOMY_QUALIFIER", &e.anatomy_qualifier),
                ("SUBCELLULAR", &e.cellular_component),
                ("SUBCELLULAR_QUALIFIER", &e.cellular_component_qualifier),
            ],
        ),
        (QuickMode::Phenotype, Some(Criteria::Phenotype(f))) => (
            Class::Allele,
            "phenotype_tab",
            "phe",
            "PHE",
            [
                ("PHE", &f.phenotype_class),
                ("PHEM", &f.class_refinement),
                ("PHEMQ", &f.class_refinement_qualifier),
                ("PHE2", &f.affected_anatomy),
                ("PHEM2", &f.anatomy_refinement),
                ("PHEMQ2", &f.anatomy_refinement_qualifier),
            ],
        ),
        _ => {
            return Err(invalid(
                "criteria",
                "supply the expression or phenotype fields for the selected mode",
            ));
        }
    };
    let mut fields = Vec::new();
    for (name, value) in values {
        if let Some(raw) = value {
            let value = raw.trim();
            if value.is_empty()
                || raw.chars().any(char::is_control)
                || raw.len() > 256
                || value.as_bytes().windows(3).any(|v| {
                    v[0] == b'%' && (b'0'..=b'7').contains(&v[1]) && v[2].is_ascii_hexdigit()
                })
                || value.contains(['.', '*', '[', '^', '$', '\\', '{', '}'])
                || value
                    .split_once(char::is_whitespace)
                    .is_some_and(|(n, _)| n.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(invalid(
                    "criteria",
                    "use a literal term up to 256 bytes; controls, ASCII percent escapes, numeric position prefixes and . * [ ^ $ \\ { } are unsupported. Supply the ontology ID when a name contains excluded punctuation",
                ));
            }
            fields.push((name, value.to_owned()));
        }
    }
    if fields.is_empty() {
        return Err(invalid(
            "criteria",
            "supply at least one nonempty curated criterion",
        ));
    }
    fields.extend([
        ("tab", tab.into()),
        ("db", db.into()),
        ("mode", "CMT".into()),
        ("caller", caller.into()),
    ]);
    if class == Class::Allele {
        fields.push(("species", "Dmel".into()));
    }
    Ok((class, fields))
}

fn membership(html: &str, release: &str, class: Class) -> ToolResult<Vec<String>> {
    website::check_release(TOOL, html, release)?;
    let bad = || unavailable("could not verify the curated annotation result");
    let title = html.contains(r#"<span id="page-name">No matches</span>"#);
    let empty = html.contains("<h3>Your query produced no matches</h3>");
    let marker = "var FlyBaseHitList = ";
    let Some((before, tail)) = html.split_once(marker) else {
        return if class == Class::Allele && title && empty && html.trim_end().ends_with("</html>") {
            Ok(vec![])
        } else {
            Err(bad())
        };
    };
    if title
        || empty
        || !html.trim_end().ends_with("</html>")
        || !before
            .trim_end()
            .ends_with(r#"<script type="text/javascript">"#)
        || !before.contains(r#"<span id="page-name">HitList</span>"#)
    {
        return Err(bad());
    }
    let mut iter = serde_json::Deserializer::from_str(tail).into_iter::<HitList>();
    let list = iter.next().and_then(Result::ok).ok_or_else(bad)?;
    let rest = &tail[iter.byte_offset()..];
    let prefix = class.prefix();
    if (class == Class::Allele && list.ids.is_empty())
        || !rest.trim_start().starts_with(';')
        || !rest.contains("</script>")
        || rest.contains(marker)
        || list.counts.get(prefix).map(|v| v.count) != Some(list.ids.len())
        || list
            .counts
            .iter()
            .any(|(key, v)| key != prefix && v.count != 0)
        || list.ids.iter().any(|id| {
            !id.strip_prefix(prefix)
                .is_some_and(|s| s.len() == 7 && s.bytes().all(|b| b.is_ascii_digit()))
        })
        || list.ids.windows(2).any(|p| p[0] >= p[1])
    {
        return Err(bad());
    }
    if list.ids.len() > MAX_MATCHES {
        return Err(ToolError::LimitExceeded {
            tool: TOOL,
            message: "more than 100,000 matching records; narrow the criteria".into(),
        });
    }
    Ok(list.ids)
}

pub(super) async fn search(server: &FlyBaseServer, p: &QuickParams) -> ToolResult<CallToolResult> {
    let (class, form) = fields(p)?;
    let ids = RESULTS
        .try_get_with((server.release.clone(), form.clone()), async {
            let _permit = server.limits.website(TOOL).await?;
            let response = website::client(TOOL)?
                .post(FORM_URL)
                .form(&form)
                .send()
                .await
                .map_err(|_| {
                    unavailable("could not reach the FlyBase curated annotation search")
                })?;
            Ok::<_, ToolError>(Arc::new(membership(
                &html_body(response).await?,
                &server.release,
                class,
            )?))
        })
        .await
        .map_err(|e| (*e).clone())?;
    let offset = p.offset.unwrap_or(0) as usize;
    let start = offset.min(ids.len());
    let end = (start + clamp_limit(p.limit) as usize).min(ids.len());
    let (noun, species) = match class {
        Class::Gene => ("gene", None),
        Class::Allele => ("allele", Some("Dmel")),
    };
    Ok(Envelope::new(TOOL, &server.release)
        .summary(format!(
            "{} matching {noun} records; returning {}.",
            ids.len(),
            end - start
        ))
        .field("mode", json!(p.mode))
        .field("criteria", json!(p.criteria))
        .field("data_class", json!(noun))
        .field("species_filter", json!(species))
        .field("total", json!(ids.len()))
        .field("offset", json!(offset))
        .field("next_offset", json!((end < ids.len()).then_some(end)))
        .field("ids", json!(&ids[start..end]))
        .finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn criteria_are_scoped_to_their_form() {
        let valid: QuickParams = serde_json::from_value(json!({
            "mode": "phenotype", "criteria": {"phenotype_class": "lethal", "class_refinement": "recessive"}
        })).unwrap();
        assert!(fields(&valid).is_ok());
        for args in [
            json!({"mode":"phenotype","criteria":{"anatomy":"wing"}}),
            json!({"mode":"phenotype","criteria":{}}),
            json!({"mode":"curated_expression","criteria":{"anatomy":"3 wing"}}),
            json!({"mode":"curated_expression","criteria":{"anatomy":"wing.*"}}),
            json!({"mode":"curated_expression","criteria":{"anatomy":"wing%20disc"}}),
            json!({"mode":"curated_expression","criteria":{"anatomy":format!("{}wing"," ".repeat(256))}}),
            json!({"mode":"curated_expression","criteria":{"stage":"adult"},"record_class":"FBal"}),
        ] {
            assert!(fields(&serde_json::from_value(args).unwrap()).is_err());
        }
        assert!(
            serde_json::from_value::<QuickParams>(json!({
                "mode":"phenotype","criteria":{"unsupported":"lethal"}
            }))
            .is_err()
        );
    }
    #[test]
    fn accepts_only_verified_class_specific_results() {
        let title = r#"<span id="page-name">HitList</span><strong id="release">version FB2026_03, released September</strong>"#;
        let list = r#"var FlyBaseHitList = {"ids":["FBal0000001"],"counts":{"FBal":{"count":1}}};"#;
        let html = format!(r#"{title}<script type="text/javascript">{list}</script></html>"#);
        assert!(membership(html.trim_end_matches("</html>"), "FB2026_03", Class::Allele).is_err());
        assert_eq!(
            membership(&html, "FB2026_03", Class::Allele).unwrap(),
            ["FBal0000001"]
        );
        assert!(membership(&html, "FB2026_03", Class::Gene).is_err());
        assert!(membership(&html, "FB2026_04", Class::Allele).is_err());
        assert!(
            membership(
                &html.replace("count\":1", "count\":0"),
                "FB2026_03",
                Class::Allele
            )
            .is_err()
        );
        let unexpected_zero = html
            .replace("\"FBal0000001\"", "")
            .replace("\"count\":1", "\"count\":0");
        assert!(membership(&unexpected_zero, "FB2026_03", Class::Allele).is_err());
        assert!(
            membership(
                &unexpected_zero.replace("FBal", "FBgn"),
                "FB2026_03",
                Class::Gene
            )
            .unwrap()
            .is_empty()
        );
        let empty = title.replace("HitList", "No matches")
            + "<h3>Your query produced no matches</h3></html>";
        assert!(
            membership(&empty, "FB2026_03", Class::Allele)
                .unwrap()
                .is_empty()
        );
        assert!(membership(&empty, "FB2026_03", Class::Gene).is_err());
    }
}
