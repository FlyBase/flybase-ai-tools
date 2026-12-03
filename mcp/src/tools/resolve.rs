mod doi;

use crate::backends::cache::ResponseCache;
use crate::{
    backends::{chado::Chado, species::normalize_species},
    error::{ToolError, ToolResult},
    output::{Envelope, complete, report_link},
    server::FlyBaseServer,
};
use regex::Regex;
use rmcp::{
    ErrorData, handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

#[derive(Deserialize, Serialize, JsonSchema, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum DataClass {
    Gene,
    Allele,
    Insertion,
    Construct,
    Aberration,
    Balancer,
    GeneGroup,
    DiseaseModel,
    Stock,
    Ortholog,
    SplitSystemCombination,
    CellLine,
    Library,
    Strain,
    // FlyBase publication reference (FBrf).
    Reference,
}

impl DataClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gene => "gene",
            Self::Allele => "allele",
            Self::Insertion => "insertion",
            Self::Construct => "construct",
            Self::Aberration => "aberration",
            Self::Balancer => "balancer",
            Self::GeneGroup => "gene_group",
            Self::DiseaseModel => "disease_model",
            Self::Stock => "stock",
            Self::Ortholog => "ortholog",
            Self::SplitSystemCombination => "split_system_combination",
            Self::CellLine => "cell_line",
            Self::Library => "library",
            Self::Strain => "strain",
            Self::Reference => "reference",
        }
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolveParams {
    /// Symbol (N, dpp, w[1118]), full name (Notch), synonym, FlyBase ID (incl. obsolete/secondary), DOI, or VFB image ID (VFB_...).
    pub query: String,
    /// Species code (e.g. Dmel, Hsap). Default: any.
    pub species: Option<String>,
    /// Restrict to one data class.
    pub data_class: Option<DataClass>,
    /// Max matches (default 10, max 100).
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub id: String,
    pub data_class: String,
    pub species: String,
    pub symbol: Option<String>,
    pub matched: String,
    pub name_kind: String,
    pub is_current: bool,
    pub sim: f32,
    pub score: i32,
}

#[derive(Debug, Serialize)]
pub struct IdStatus {
    pub input: String,
    pub current_ids: Vec<String>,
    pub symbol: Option<String>,
    pub status: &'static str,
    /// The owning Chado feature for a single current or updated ID, when feature-backed.
    #[serde(skip)]
    pub feature_id: Option<i32>,
}

/// FBxx + 7 digits, or 10 digits for ortholog features, physical interactions and sequence features.
/// Also passed as a POSIX regular expression with C collation to the external ID query.
pub(crate) const FLYBASE_ID_PATTERN: &str = "^FB([a-z]{2}[0-9]{7}|(og|ig|sf)[0-9]{10})$";

pub fn looks_like_fb_id(q: &str) -> bool {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(FLYBASE_ID_PATTERN).expect("FlyBase ID pattern"));
    PATTERN.is_match(q)
}

/// Canonicalize the prefix of FB-ID-shaped input ("fbgn0004647", "FBGN0004647" -> "FBgn0004647").
/// Anything that is not shaped like an ID is returned unchanged.
pub fn normalize_fb_prefix(q: &str) -> Cow<'_, str> {
    let b = q.as_bytes();
    let shaped = (b.len() == 11 || b.len() == 14)
        && b[..2].eq_ignore_ascii_case(b"FB")
        && b[2..4].iter().all(u8::is_ascii_alphabetic)
        && b[4..].iter().all(u8::is_ascii_digit);
    if !shaped {
        return Cow::Borrowed(q);
    }
    let canonical = format!("FB{}{}", q[2..4].to_ascii_lowercase(), &q[4..]);
    if canonical == q {
        Cow::Borrowed(q)
    } else {
        Cow::Owned(canonical)
    }
}

/// Escape LIKE wildcards (backslash, percent, underscore) so the query matches literally with `escape '\'`.
pub(crate) fn like_escape(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    for ch in q.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub fn class_of(id: &str) -> &'static str {
    match id.get(..4).unwrap_or("") {
        "FBgn" => "gene",
        "FBig" => "physical_interaction",
        "FBal" => "allele",
        "FBti" => "insertion",
        "FBtp" => "construct",
        "FBto" => "experimental_tool",
        "FBab" => "aberration",
        "FBba" => "balancer",
        "FBst" => "stock",
        "FBrf" => "reference",
        "FBgg" => "gene_group",
        "FBhh" => "disease_model",
        "FBtr" => "transcript",
        "FBpp" => "polypeptide",
        "FBog" => "ortholog",
        "FBtc" => "cell_line",
        "FBsn" => "strain",
        "FBlc" => "library",
        "FBco" => "split_system_combination",
        "FBmc" => "engineered_plasmid",
        "FBms" => "molecular_segment",
        "FBsf" => "sequence_feature",
        "FBte" => "transposable_element",
        "FBcl" => "clone",
        "FBch" => "chemical",
        "FBcv" | "FBbt" | "FBdv" => "cv_term",
        _ => "unknown",
    }
}

/// Tie-break order on equal score: genes first, then the classes a name most often also belongs to.
fn class_rank(class: &str) -> u8 {
    match class {
        "gene" => 0,
        "allele" => 1,
        "transcript" => 2,
        "polypeptide" => 3,
        "insertion" => 4,
        "construct" => 5,
        "aberration" => 6,
        "balancer" => 7,
        _ => 8,
    }
}

/// Rank: exact symbol > exact name of any kind > symbol prefix > other prefix > trigram similarity; a current name outranks any stale one; Dmel preferred when species unspecified.
/// Equal scores order by data class (gene first, see `class_rank`), then ID.
/// One entry per ID (best score wins, ties broken by matched name).
pub fn rank(query: &str, mut c: Vec<Candidate>, species: Option<&str>) -> Vec<Candidate> {
    let q = query.to_lowercase();
    for x in &mut c {
        let m = x.matched.to_lowercase();
        let mut s = if m == q && x.name_kind == "symbol" {
            1000
        } else if m == q {
            800
        } else if m.starts_with(&q) && x.name_kind == "symbol" {
            450
        } else if m.starts_with(&q) {
            400
        } else {
            (x.sim * 300.0) as i32
        };
        if x.is_current {
            s += 500;
        }
        if species.is_none() && x.species == "Dmel" {
            s += 50;
        }
        x.score = s;
    }
    c.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(class_rank(&a.data_class).cmp(&class_rank(&b.data_class)))
            .then(a.id.cmp(&b.id))
            .then(a.matched.cmp(&b.matched))
    });
    let mut seen = HashSet::new();
    c.retain(|x| seen.insert(x.id.clone()));
    c
}

/// Resolve a non-FB-ID symbol or name (e.g. "dpp", "Notch", "CyO") to a single unambiguous
/// Resolve a batch of non-FB-ID symbols/names to unambiguous FlyBase IDs in one indexed SQL query.
///
/// Resolution tiers per input:
/// 1. Exact-case current `symbol` match (`name_kind == "symbol" && matched == input`), which
///    disambiguates case-distinct Dmel symbols such as `dl` (dorsal) vs `Dl` (Delta) or `h` vs `H`.
/// 2. If `require_exact_case_symbol` is true, stop here (returns absent from the map if none matched).
/// 3. Case-insensitive current `symbol` match.
/// 4. Case-insensitive current `fullname` match.
///
/// Within the highest non-empty tier, if multiple distinct entities survive, returns
/// `ToolError::InvalidInput` listing the top candidates. Unmatched inputs are omitted from the map.
pub async fn resolve_symbols_batch(
    chado: &Chado,
    tool: &'static str,
    arg: &'static str,
    inputs: &[String],
    species: Option<&str>,
    allowed_classes: Option<&[&str]>,
    require_exact_case_symbol: bool,
) -> ToolResult<HashMap<String, String>> {
    let mut distinct: Vec<String> = inputs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && s.len() <= 200)
        .map(str::to_owned)
        .collect();
    distinct.sort();
    distinct.dedup();
    if distinct.is_empty() {
        return Ok(HashMap::new());
    }
    let classes_vec: Option<Vec<String>> =
        allowed_classes.map(|cs| cs.iter().map(|c| (*c).to_string()).collect());
    let rows = chado
        .query(
            tool,
            "resolve/exact_symbols",
            &[&distinct, &species, &classes_vec],
        )
        .await?;

    struct ExactRow {
        id: String,
        data_class: String,
        species: String,
        matched: String,
        name_kind: String,
        symbol: Option<String>,
    }

    let mut by_input: HashMap<String, Vec<ExactRow>> = HashMap::new();
    for r in rows {
        let inp: String = r.get("input");
        by_input.entry(inp).or_default().push(ExactRow {
            id: r.get("entity_id"),
            data_class: r.get("data_class"),
            species: r.get::<_, Option<String>>("species").unwrap_or_default(),
            matched: r.get("matched"),
            name_kind: r.get("name_kind"),
            symbol: r.get("current_symbol"),
        });
    }

    let mut resolved = HashMap::new();
    for q in &distinct {
        let Some(cands) = by_input.get(q) else {
            continue;
        };
        let exact_case_sym: Vec<&ExactRow> = cands
            .iter()
            .filter(|c| c.name_kind == "symbol" && c.matched == *q)
            .collect();
        let tier: Vec<&ExactRow> = if !exact_case_sym.is_empty() {
            exact_case_sym
        } else if require_exact_case_symbol {
            continue;
        } else {
            let any_sym: Vec<&ExactRow> =
                cands.iter().filter(|c| c.name_kind == "symbol").collect();
            if !any_sym.is_empty() {
                any_sym
            } else {
                cands.iter().collect()
            }
        };

        // Deduplicate by entity_id while keeping SQL priority order.
        let mut unique: Vec<&ExactRow> = Vec::new();
        for c in tier {
            if !unique.iter().any(|u| u.id == c.id) {
                unique.push(c);
            }
        }
        if unique.is_empty() {
            continue;
        }
        if unique.len() == 1 {
            resolved.insert(q.clone(), unique[0].id.clone());
        } else {
            unique.sort_by_key(|c| class_rank(&c.data_class));
            let opts: Vec<String> = unique
                .iter()
                .take(5)
                .map(|c| {
                    let sp = if c.species.is_empty() {
                        c.data_class.clone()
                    } else {
                        format!("{} {}", c.species, c.data_class)
                    };
                    format!(
                        "{} ({}, {sp})",
                        c.id,
                        c.symbol.as_deref().unwrap_or(&c.matched)
                    )
                })
                .collect();
            return Err(ToolError::InvalidInput {
                tool,
                arg,
                message: format!(
                    "'{q}' is ambiguous; pass an exact FlyBase ID: {}",
                    opts.join(", ")
                ),
            });
        }
    }
    Ok(resolved)
}

/// Resolve a single non-FB-ID symbol or name (e.g. "dpp", "Notch", "CyO") to an unambiguous
/// FlyBase ID via indexed exact matching.
pub async fn resolve_symbol_to_id(
    chado: &Chado,
    tool: &'static str,
    arg: &'static str,
    input: &str,
    species: Option<&str>,
    allowed_classes: Option<&[&str]>,
    require_exact_case_symbol: bool,
) -> ToolResult<Option<String>> {
    let q = input.trim();
    if q.is_empty() || q.len() > 200 {
        return Ok(None);
    }
    let map = resolve_symbols_batch(
        chado,
        tool,
        arg,
        &[q.to_owned()],
        species,
        allowed_classes,
        require_exact_case_symbol,
    )
    .await?;
    Ok(map.into_values().next())
}

/// Status of each ID in one batched query (`= any($1)`); one entry per input, in input order (a duplicated
/// input gets two entries).
pub async fn resolve_ids(
    chado: &Chado,
    tool: &'static str,
    ids: &[String],
) -> ToolResult<Vec<IdStatus>> {
    let rows = chado.query(tool, "resolve/id_status", &[&ids]).await?;
    let mut by_input = HashMap::<&str, Vec<_>>::new();
    for row in &rows {
        by_input.entry(row.get("input")).or_default().push(row);
    }
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let matches = by_input
            .get(id.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let pick = |status: &str| -> Vec<(String, Option<String>, Option<i32>)> {
            matches
                .iter()
                .filter(|r| r.get::<_, &str>("status") == status)
                .map(|r| (r.get("uniquename"), r.get("name"), r.get("feature_id")))
                .collect()
        };
        let current = pick("current");
        let secondary = pick("secondary");
        let obsolete = matches
            .iter()
            .any(|r| r.get::<_, &str>("status") == "obsolete");
        let (status, list) = if !current.is_empty() {
            ("current", current)
        } else if secondary.len() == 1 {
            ("updated", secondary)
        } else if secondary.len() > 1 {
            ("split", secondary)
        } else if obsolete {
            ("obsolete", vec![])
        } else {
            ("unknown", vec![])
        };
        let feature_id = match list.as_slice() {
            [(_, _, feature_id)] => *feature_id,
            _ => None,
        };
        out.push(IdStatus {
            input: id.clone(),
            feature_id,
            symbol: list.first().and_then(|x| x.1.clone()),
            current_ids: list.into_iter().map(|x| x.0).collect(),
            status,
        });
    }
    Ok(out)
}

#[tool_router(router = tool_router_resolve, vis = "pub")]
impl FlyBaseServer {
    #[tool(
        name = "resolve",
        description = "Resolve a FlyBase symbol, full name, synonym, stock number, secondary/obsolete ID, publication DOI, or Virtual Fly Brain image ID (VFB_...) to current FlyBase ID(s). Use `search` for free text or `validate_ids` for batches."
    )]
    pub async fn resolve(
        &self,
        Parameters(p): Parameters<ResolveParams>,
    ) -> Result<CallToolResult, ErrorData> {
        const T: &str = "resolve";
        let started = std::time::Instant::now();
        let res = async {
            let key = ResponseCache::key(T, &p);
            self.caches
                .response
                .get_or_else(key, async {
                    let _permit = self.limits.light(T).await?;
                    self.resolve_impl(p).await
                })
                .await
        }
        .await;
        Ok(complete(T, started, res))
    }

    async fn resolve_impl(&self, p: ResolveParams) -> ToolResult<CallToolResult> {
        const T: &str = "resolve";
        let q = p.query.trim();
        if q.len() <= 2048
            && let Some(doi) = doi::identifier(q)?
        {
            return doi::resolve(self, &p, &doi).await;
        }
        if q.is_empty() || q.len() > 200 {
            return Err(ToolError::InvalidInput {
                tool: T,
                arg: "query",
                message: "must be 1 to 200 characters".into(),
            });
        }
        let q = normalize_fb_prefix(q);
        let q = q.as_ref();
        if p.data_class == Some(DataClass::Reference)
            && !(q.starts_with("FBrf") && looks_like_fb_id(q))
        {
            return Err(ToolError::InvalidInput {
                tool: T, arg: "query", message: "for reference lookup supply an exact DOI or an FBrf ID; use search for publication text".into(),
            });
        }
        let species = match &p.species {
            Some(s) => Some(normalize_species(&self.chado, T, s).await?),
            None => None,
        };
        if let Some(suffix) = q.strip_prefix("VFB_")
            && suffix.len() == 8
            && suffix
                .bytes()
                .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase())
        {
            if p.data_class
                .is_some_and(|class| class != DataClass::Construct)
            {
                return Err(ToolError::InvalidInput {
                    tool: T,
                    arg: "data_class",
                    message: "Virtual Fly Brain expression images link to recombinant constructs"
                        .into(),
                });
            }
            let rows = self
                .chado
                .query(T, "resolve/vfb_image", &[&q, &species])
                .await?;
            if rows.is_empty() {
                return Err(ToolError::NotFound {
                    tool: T,
                    message: format!(
                        "no current FlyBase construct matches image '{q}' with the supplied filters"
                    ),
                });
            }
            let matches: Vec<_> = rows
                .iter()
                .take(p.limit.unwrap_or(10).clamp(1, 100) as usize)
                .map(|r| {
                    let id: &str = r.get("id");
                    json!({"id":id, "data_class":"construct", "matched":q, "match_kind":"vfb_expression_image",
                        "species":r.get::<_, &str>("species"),
                        "symbol":r.get::<_, Option<&str>>("symbol").map(crate::report::strip_markup)})
                })
                .collect();
            let mut env = Envelope::new(T, &self.release)
                .summary(format!(
                    "Virtual Fly Brain expression image {q} is linked to {} construct(s).",
                    rows.len()
                ))
                .field("total_matches", json!(rows.len()))
                .field("ambiguous", json!(rows.len() > 1))
                .field("matches", json!(matches));
            if rows.len() == 1 {
                env = env.link("report", report_link(rows[0].get("id")));
            }
            return Ok(env.finish());
        }
        let explicit_limit = p.limit.is_some();
        let limit = p.limit.unwrap_or(10).clamp(1, 100) as usize;
        let mut matches = Vec::new();
        if looks_like_fb_id(q) {
            let st = resolve_ids(&self.chado, T, &[q.to_string()])
                .await?
                .remove(0);
            match st.status {
                "unknown" => return Err(ToolError::NotFound { tool: T, message: format!("{q} is not a current, secondary, or obsolete FlyBase ID") }),
                "current" => matches.push(json!({"id": st.current_ids[0], "symbol": st.symbol, "status": "current", "data_class": class_of(&st.current_ids[0])})),
                "obsolete" => matches.push(json!({"id": q, "status": "obsolete", "replaced_by": [], "data_class": class_of(q)})),
                _ => matches.push(json!({"id": q, "status": st.status, "replaced_by": st.current_ids, "symbol": st.symbol, "data_class": class_of(q)})),
            }
        } else {
            let species = species.as_deref();
            let class = p.data_class.map(DataClass::as_str);
            let escaped = like_escape(q);
            let rows = self
                .chado
                .query(T, "resolve/candidates", &[&q, &species, &class, &escaped])
                .await?;
            let cands: Vec<Candidate> = rows
                .iter()
                .map(|r| Candidate {
                    id: r.get("entity_id"),
                    data_class: r.get("data_class"),
                    // Some names (e.g. cell lines) carry no organism; a NULL species reads as "".
                    species: r.get::<_, Option<String>>("species").unwrap_or_default(),
                    symbol: r.get("current_symbol"),
                    matched: r.get("name"),
                    name_kind: r.get("name_kind"),
                    is_current: r.get("is_current"),
                    sim: r.get("sim"),
                    score: 0,
                })
                .collect();
            if cands.is_empty() {
                return Err(ToolError::NotFound {
                    tool: T,
                    message: format!("no FlyBase entity matches '{q}'; try search for free text"),
                });
            }
            let ranked = rank(q, cands, species);
            let take_n = if !explicit_limit && ranked[0].score >= 1300 {
                let exact_cnt = ranked.iter().take_while(|c| c.score >= 1300).count();
                (exact_cnt + 3).min(limit)
            } else {
                limit
            };
            for c in ranked.into_iter().take(take_n) {
                let mut obj = serde_json::Map::new();
                obj.insert("id".into(), json!(c.id));
                if let Some(sym) = &c.symbol {
                    obj.insert("symbol".into(), json!(sym));
                }
                obj.insert("data_class".into(), json!(c.data_class));
                if !c.species.is_empty() {
                    obj.insert("species".into(), json!(c.species));
                }
                if c.symbol.as_deref() != Some(c.matched.as_str()) {
                    obj.insert("matched".into(), json!(c.matched));
                }
                if c.name_kind != "symbol" {
                    obj.insert("match_kind".into(), json!(c.name_kind));
                }
                matches.push(serde_json::Value::Object(obj));
            }
        }
        let top = &matches[0];
        let replaced: Vec<&str> = top["replaced_by"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        // Link the current entity: the replacement for an updated or split ID, else the match itself.
        let top_id = replaced
            .first()
            .copied()
            .or(top["id"].as_str())
            .unwrap_or("?")
            .to_string();
        let class = top["data_class"].as_str().unwrap_or("?");
        let symbol_note = top["symbol"]
            .as_str()
            .map(|s| format!(", symbol {s}"))
            .unwrap_or_default();
        let summary = match top["status"].as_str() {
            Some("updated") => {
                format!(
                    "'{q}' is a secondary ID; it was replaced by {top_id} ({class}{symbol_note})."
                )
            }
            Some("split") => format!(
                "'{q}' was split into {}. Linked the first; check each before use.",
                replaced.join(", ")
            ),
            Some("obsolete") => {
                format!("'{q}' is an obsolete FlyBase ID with no current replacement.")
            }
            _ => format!(
                "'{q}' resolves to {top_id} ({class}{symbol_note}). {} match(es).",
                matches.len()
            ),
        };
        Ok(Envelope::new(T, &self.release)
            .summary(summary)
            .link("report", report_link(&top_id))
            .field("matches", json!(matches))
            .finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c(id: &str, matched: &str, kind: &str, species: &str, current: bool, sim: f32) -> Candidate {
        Candidate {
            id: id.into(),
            data_class: "gene".into(),
            species: species.into(),
            symbol: None,
            matched: matched.into(),
            name_kind: kind.into(),
            is_current: current,
            sim,
            score: 0,
        }
    }
    #[test]
    fn current_fullname_beats_stale_symbol() {
        let r = rank(
            "notch",
            vec![
                c("FBgn_stale", "notch", "symbol", "Dmel", false, 1.0),
                c("FBgn_cur", "Notch", "fullname", "Dmel", true, 1.0),
            ],
            None,
        );
        assert_eq!(r[0].id, "FBgn_cur");
        assert_eq!(r[0].score, 1350);
        assert_eq!(r[1].score, 1050);
    }
    #[test]
    fn kept_candidate_per_id_is_deterministic() {
        let a = c("FBgn1", "Notch", "fullname", "Dmel", true, 1.0);
        let b = c("FBgn1", "notch", "fullname", "Dmel", true, 1.0);
        let x = rank("notch", vec![a.clone(), b.clone()], None);
        let y = rank("notch", vec![b, a], None);
        assert_eq!(x.len(), 1);
        assert_eq!(x[0].matched, y[0].matched);
        assert_eq!(x[0].matched, "Notch");
    }
    #[test]
    fn gene_beats_alleles_on_equal_score() {
        let mut ct = c("FBal0002094", "notch", "synonym", "Dmel", true, 1.0);
        ct.data_class = "allele".into();
        let mut vg = c("FBal0017897", "Notch", "synonym", "Dmel", true, 1.0);
        vg.data_class = "allele".into();
        let mut tr = c("FBtr0000001", "Notch", "synonym", "Dmel", true, 1.0);
        tr.data_class = "transcript".into();
        let n = c("FBgn0004647", "Notch", "fullname", "Dmel", true, 1.0);
        let r = rank("Notch", vec![tr, ct, vg, n], Some("Dmel"));
        assert!(r.iter().all(|x| x.score == 1300));
        let ids: Vec<&str> = r.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(
            ids,
            ["FBgn0004647", "FBal0002094", "FBal0017897", "FBtr0000001"]
        );
    }
    #[test]
    fn like_escape_quotes_wildcards() {
        assert_eq!(like_escape("w[1118]"), "w[1118]");
        assert_eq!(like_escape("50%_a\\b"), "50\\%\\_a\\\\b");
    }
    #[test]
    fn exact_symbol_beats_fullname_and_prefix() {
        let r = rank(
            "N",
            vec![
                c("FBgn0001", "Notch", "fullname", "Dmel", true, 0.3),
                c("FBgn0004647", "N", "symbol", "Dmel", true, 1.0),
                c("FBgn0002", "Nup", "symbol", "Dmel", true, 0.5),
            ],
            None,
        );
        assert_eq!(r[0].id, "FBgn0004647");
        assert_eq!(r[1].id, "FBgn0002");
    }
    #[test]
    fn dmel_bonus_only_when_species_unspecified() {
        let a = rank(
            "N",
            vec![
                c("FBgn_sim", "N", "symbol", "Dsim", true, 1.0),
                c("FBgn_mel", "N", "symbol", "Dmel", true, 1.0),
            ],
            None,
        );
        assert_eq!(a[0].id, "FBgn_mel");
        let b = rank(
            "N",
            vec![
                c("FBgn_sim", "N", "symbol", "Dsim", true, 1.0),
                c("FBgn_mel", "N", "symbol", "Dmel", true, 1.0),
            ],
            Some("Dsim"),
        );
        assert_eq!(b[0].score, b[1].score);
    }
    #[test]
    fn same_id_appears_once_with_best_score() {
        let r = rank(
            "notch",
            vec![
                c("FBgn0004647", "Notch", "fullname", "Dmel", true, 1.0),
                c("FBgn0004647", "N", "symbol", "Dmel", true, 0.2),
            ],
            None,
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].score, 1350);
    }
    #[test]
    fn fb_prefix_is_canonicalized_only_for_id_shaped_input() {
        assert_eq!(normalize_fb_prefix("fbgn0004647"), "FBgn0004647");
        assert_eq!(normalize_fb_prefix("FBGN0004647"), "FBgn0004647");
        assert_eq!(normalize_fb_prefix("FBog0000012345"), "FBog0000012345");
        assert!(matches!(
            normalize_fb_prefix("FBgn0004647"),
            Cow::Borrowed(_)
        ));
        assert_eq!(normalize_fb_prefix("fbgn004647"), "fbgn004647");
        assert_eq!(normalize_fb_prefix("Notch"), "Notch");
        assert_eq!(normalize_fb_prefix("fb1n0004647"), "fb1n0004647");
        assert!(looks_like_fb_id(&normalize_fb_prefix("FBAL0012701")));
    }
    #[test]
    fn fb_id_detection_and_class() {
        assert!(looks_like_fb_id("FBgn0004647"));
        assert!(looks_like_fb_id("FBog0000012345"));
        assert!(!looks_like_fb_id("FBgn004647"));
        assert!(!looks_like_fb_id("Notch"));
        assert_eq!(class_of("é"), "unknown");
        assert_eq!(class_of("FB"), "unknown");
        assert_eq!(class_of("FBal0012701"), "allele");
    }
}
