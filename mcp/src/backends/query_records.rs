use super::query_expression::{self, ExpressionTerms};
use crate::error::{ToolError, ToolResult};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use rusqlite::{
    Connection, OptionalExtension, functions::FunctionFlags, params, params_from_iter, types::Value,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, OwnedMutexGuard, oneshot};

pub(crate) const TOOL: &str = "query_records";
pub(crate) const MAX_CLAUSES: usize = 8;
pub(crate) const MAX_WITHIN_IDS: usize = 10_000;
const MAX_TEXT_BYTES: usize = 200;
const EXECUTION_BUDGET: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RecordClass {
    Gene,
    Allele,
    Insertion,
    Transcript,
    Polypeptide,
    Aberration,
    Balancer,
    NaturalTransposon,
    SequenceFeature,
    Reference,
    Stock,
    Clone,
    Library,
    Construct,
}

impl RecordClass {
    pub(crate) const ALL: [Self; 14] = [
        Self::Gene,
        Self::Allele,
        Self::Insertion,
        Self::Transcript,
        Self::Polypeptide,
        Self::Aberration,
        Self::Balancer,
        Self::NaturalTransposon,
        Self::SequenceFeature,
        Self::Reference,
        Self::Stock,
        Self::Clone,
        Self::Library,
        Self::Construct,
    ];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Gene => "gene",
            Self::Allele => "allele",
            Self::Insertion => "insertion",
            Self::Transcript => "transcript",
            Self::Polypeptide => "polypeptide",
            Self::Aberration => "aberration",
            Self::Balancer => "balancer",
            Self::NaturalTransposon => "natural_transposon",
            Self::SequenceFeature => "sequence_feature",
            Self::Reference => "reference",
            Self::Stock => "stock",
            Self::Clone => "clone",
            Self::Library => "library",
            Self::Construct => "construct",
        }
    }

    pub(crate) fn uses_website_species_choices(self) -> bool {
        matches!(
            self,
            Self::Reference | Self::Stock | Self::Clone | Self::Library | Self::Construct
        )
    }

    pub(crate) fn from_website_target(target: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|class| {
            // The website groups FBtp, FBmc and FBms under one fbtp target.
            let code = match class {
                Self::Construct => "FBtp",
                _ => class.id_prefixes()[0],
            };
            code.eq_ignore_ascii_case(target)
        })
    }

    fn id_prefixes(self) -> &'static [&'static str] {
        match self {
            Self::Gene => &["FBgn"],
            Self::Allele => &["FBal"],
            Self::Insertion => &["FBti"],
            Self::Transcript => &["FBtr"],
            Self::Polypeptide => &["FBpp"],
            Self::Aberration => &["FBab"],
            Self::Balancer => &["FBba"],
            Self::NaturalTransposon => &["FBte"],
            Self::SequenceFeature => &["FBsf"],
            Self::Reference => &["FBrf"],
            Self::Stock => &["FBst"],
            Self::Clone => &["FBcl"],
            Self::Library => &["FBlc"],
            Self::Construct => &["FBmc", "FBms", "FBtp"],
        }
    }

    fn canonical_id(self, value: &str, argument: &'static str) -> ToolResult<String> {
        let prefixes = self.id_prefixes();
        let prefix = value
            .as_bytes()
            .get(..4)
            .and_then(|id| {
                prefixes
                    .iter()
                    .find(|prefix| id.eq_ignore_ascii_case(prefix.as_bytes()))
            })
            .ok_or_else(|| {
                invalid(
                    argument,
                    format!("expected a {} identifier", prefixes.join(" or ")),
                )
            })?;
        validate_id(value, Some(prefix), argument)?;
        Ok(format!("{prefix}{}", &value[4..]))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Id,
    ExternalId,
    ExternalIdList,
    IntegerText,
    GeneId,
    Symbol,
    SymbolList,
    IdList,
    Linked,
    Numeric,
    Label,
    LineLabel,
    Word,
    WordList,
    ControlledText,
    GoTerm,
    ExpressionStatement,
}

impl Mode {
    fn parse(mode: &str) -> Result<Self> {
        Ok(match mode {
            "id" => Self::Id,
            "external_id" => Self::ExternalId,
            "external_id_list" => Self::ExternalIdList,
            "integer_text" => Self::IntegerText,
            "gene_id" => Self::GeneId,
            "symbol" => Self::Symbol,
            "symbol_list" => Self::SymbolList,
            "id_list" => Self::IdList,
            "linked" => Self::Linked,
            "numeric" => Self::Numeric,
            "label" => Self::Label,
            "line_label" => Self::LineLabel,
            "word" => Self::Word,
            "word_list" => Self::WordList,
            "controlled_text" => Self::ControlledText,
            _ => anyhow::bail!("invalid query field mode {mode}"),
        })
    }
}

pub(crate) struct Field {
    pub(crate) key: &'static str,
    pub(crate) website_field: String,
    pub(crate) label: String,
    mode: Mode,
    base: bool,
    dictionary: bool,
}

impl Field {
    pub(crate) fn kind(&self) -> &'static str {
        match self.mode {
            Mode::Id | Mode::ExternalId | Mode::ExternalIdList | Mode::GeneId | Mode::IdList => {
                "identifier"
            }
            Mode::Symbol | Mode::SymbolList => "symbol",
            Mode::Linked => "related_record",
            Mode::GoTerm => "ontology_term",
            Mode::ExpressionStatement => "expression_statement",
            Mode::Label if self.key == "location_arm" => "text",
            Mode::Label | Mode::LineLabel | Mode::ControlledText => "controlled_value",
            Mode::Numeric
                if matches!(
                    self.key,
                    "inserted_element_size" | "predicted_mw" | "theoretical_pi"
                ) =>
            {
                "number"
            }
            Mode::Numeric => "integer",
            Mode::IntegerText | Mode::Word | Mode::WordList => "text",
        }
    }

    pub(crate) fn dictionary_operator(&self) -> Option<&'static str> {
        self.dictionary.then_some(match self.mode {
            Mode::LineLabel | Mode::Word | Mode::WordList | Mode::ControlledText => "phrase",
            _ => "equals",
        })
    }

    pub(crate) fn operators(&self) -> &'static [&'static str] {
        match self.mode {
            Mode::Id | Mode::GeneId => &["equals"],
            Mode::Symbol if matches!(self.key, "symbol" | "associated_gene") => {
                &["equals", "prefix", "contains"]
            }
            Mode::Symbol => &["equals", "prefix", "contains", "is_null", "is_not_null"],
            Mode::ExternalId
            | Mode::ExternalIdList
            | Mode::IntegerText
            | Mode::SymbolList
            | Mode::IdList
            | Mode::Label => &["equals", "is_null", "is_not_null"],
            Mode::Linked => &["related_id", "is_null", "is_not_null"],
            Mode::GoTerm => &["ontology_term"],
            Mode::ExpressionStatement => &["expression_matches"],
            Mode::ControlledText => &["phrase", "contains", "is_null", "is_not_null"],
            Mode::LineLabel | Mode::Word | Mode::WordList => {
                &["equals", "phrase", "contains", "is_null", "is_not_null"]
            }
            Mode::Numeric => &[
                "equals",
                "less_than",
                "greater_than",
                "between",
                "is_null",
                "is_not_null",
            ],
        }
    }
}

const FIELD_SPECS: &str = include_str!("../../data/query_records_fields.tsv");
const GBROWSE_EXON_COUNT: &str = "gbrowse_exon_count";

fn load_fields(db: &Connection) -> Result<BTreeMap<RecordClass, Vec<Field>>> {
    let mut fields: BTreeMap<RecordClass, Vec<Field>> = BTreeMap::new();
    let mut read = db.prepare(
        "SELECT label, website_field, record_count FROM field_catalog WHERE data_class=? AND selector=?",
    )?;
    for line in FIELD_SPECS.lines().filter(|line| !line.starts_with('#')) {
        let cells: Vec<_> = line.split('\t').collect();
        let [class, key, source, mode, storage, _, dictionary, _, _] = cells.as_slice() else {
            anyhow::bail!("invalid query field definition")
        };
        let Some(class) = RecordClass::ALL
            .into_iter()
            .find(|value| value.key() == *class)
        else {
            anyhow::bail!("invalid query record class {class}")
        };
        ensure!(
            matches!(*storage, "base" | "extra")
                && matches!(*dictionary, "yes" | "no")
                && key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "invalid query field definition {key}"
        );
        let (label, website_field, count): (String, String, i64) = read
            .query_row([class.key(), *key], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        ensure!(
            website_field == *source && count > 0,
            "incomplete query field {}/{key}",
            class.key()
        );
        fields.entry(class).or_default().push(Field {
            key,
            website_field,
            label,
            mode: Mode::parse(mode)?,
            base: *storage == "base",
            dictionary: *dictionary == "yes",
        });
    }
    Ok(fields)
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Operand {
    Text(String),
    Integer(i32),
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(tag = "operator", rename_all = "snake_case", deny_unknown_fields)]
pub enum Predicate {
    /// Compare a full scalar value, one list entry, or an integer.
    Equals {
        value: Operand,
        case_sensitive: Option<bool>,
    },
    /// Match the start of a symbol.
    Prefix {
        value: String,
        case_sensitive: Option<bool>,
    },
    /// Match a literal substring.
    Contains {
        value: String,
        case_sensitive: Option<bool>,
    },
    /// Match a literal phrase from an ASCII start-of-word to an end-of-word boundary.
    Phrase {
        value: String,
        case_sensitive: Option<bool>,
    },
    LessThan {
        value: i32,
    },
    GreaterThan {
        value: i32,
    },
    /// Inclusive integer range.
    Between {
        min: i32,
        max: i32,
    },
    /// Match a linked FlyBase record by its primary ID.
    RelatedId {
        value: String,
    },
    /// Match a gene in native QueryBuilder's GO term catalog.
    OntologyTerm {
        /// A complete Gene Ontology accession, such as GO:0007219.
        value: String,
        /// Include the selected term and its descendants (default true). Set false for the exact term only.
        include_descendants: Option<bool>,
    },
    /// Match canonical term accessions at their positions in one native expression statement.
    ExpressionMatches {
        value: ExpressionTerms,
    },
    IsNull,
    IsNotNull,
}

impl Predicate {
    fn key(&self) -> &'static str {
        match self {
            Self::Equals { .. } => "equals",
            Self::Prefix { .. } => "prefix",
            Self::Contains { .. } => "contains",
            Self::Phrase { .. } => "phrase",
            Self::LessThan { .. } => "less_than",
            Self::GreaterThan { .. } => "greater_than",
            Self::Between { .. } => "between",
            Self::RelatedId { .. } => "related_id",
            Self::OntologyTerm { .. } => "ontology_term",
            Self::ExpressionMatches { .. } => "expression_matches",
            Self::IsNull => "is_null",
            Self::IsNotNull => "is_not_null",
        }
    }

    fn condition(
        &self,
        data_class: RecordClass,
        field: &Field,
        column: &str,
        values: &mut Vec<Value>,
        expression_species: Option<&str>,
    ) -> ToolResult<String> {
        if !field.operators().contains(&self.key()) {
            return Err(invalid(
                "clauses",
                format!(
                    "{} does not support {}. Use list_options to view operators",
                    field.key,
                    self.key()
                ),
            ));
        }
        let condition = match self {
            Self::ExpressionMatches { value } => value.condition(expression_species, values)?,
            Self::Equals {
                value: Operand::Integer(value),
                case_sensitive,
            } => {
                if field.mode != Mode::Numeric || case_sensitive.is_some() {
                    return Err(invalid(
                        "clauses",
                        "integer comparisons apply only to numeric fields without case controls",
                    ));
                }
                values.push(i64::from(*value).into());
                format!("{column} = ?")
            }
            Self::LessThan { value } | Self::GreaterThan { value } => {
                values.push(i64::from(*value).into());
                let operator = if matches!(self, Self::LessThan { .. }) {
                    "<"
                } else {
                    ">"
                };
                format!("{column} {operator} ?")
            }
            Self::Between { min, max } => {
                if min > max {
                    return Err(invalid("clauses", "between requires min <= max"));
                }
                values.extend([
                    Value::Integer(i64::from(*min)),
                    Value::Integer(i64::from(*max)),
                ]);
                format!("{column} BETWEEN ? AND ?")
            }
            Self::RelatedId { value } => {
                let id = value.trim();
                validate_id(id, None, "clauses")?;
                values.push(id.to_ascii_lowercase().into());
                format!(
                    "instr(char(10) || lower({column}) || char(10), char(10) || ? || char(10)) > 0"
                )
            }
            Self::OntologyTerm {
                value,
                include_descendants,
            } => {
                let term = value.trim();
                if !term.strip_prefix("GO:").is_some_and(|digits| {
                    digits.len() == 7 && digits.bytes().all(|byte| byte.is_ascii_digit())
                }) {
                    return Err(invalid(
                        "clauses",
                        "give a complete GO accession such as GO:0007219",
                    ));
                }
                values.push(term.to_owned().into());
                if include_descendants.unwrap_or(true) {
                    "id IN (WITH RECURSIVE terms(term) AS (
                        VALUES (?) UNION
                        SELECT child FROM go_children JOIN terms ON parent=terms.term
                    ) SELECT record_id FROM terms JOIN go_genes USING(term))"
                        .to_owned()
                } else {
                    "id IN (SELECT record_id FROM go_genes WHERE term=?)".to_owned()
                }
            }
            Self::IsNull => format!("{column} IS NULL"),
            Self::IsNotNull => format!("{column} IS NOT NULL"),
            Self::Equals {
                value: Operand::Text(value),
                case_sensitive,
            }
            | Self::Prefix {
                value,
                case_sensitive,
            }
            | Self::Contains {
                value,
                case_sensitive,
            }
            | Self::Phrase {
                value,
                case_sensitive,
            } => {
                let value = value.trim();
                if field.mode == Mode::Numeric
                    || value.is_empty()
                    || value.len() > MAX_TEXT_BYTES
                    || !value.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
                {
                    return Err(invalid(
                        "clauses",
                        format!(
                            "use an integer for numeric fields or printable ASCII text (1–{MAX_TEXT_BYTES} bytes)"
                        ),
                    ));
                }
                match field.mode {
                    Mode::Id => {
                        let id = data_class.canonical_id(value, "clauses")?;
                        values.push(if case_sensitive.unwrap_or_default() {
                            value.to_owned().into()
                        } else {
                            id.into()
                        });
                        return Ok("id = ?".into());
                    }
                    Mode::GeneId => validate_id(value, Some("FBgn"), "clauses")?,
                    Mode::IdList => validate_id(value, None, "clauses")?,
                    _ => {}
                }
                if matches!(self, Self::Phrase { .. }) {
                    let flags = if case_sensitive.unwrap_or_default() {
                        ""
                    } else {
                        "i"
                    };
                    let pattern =
                        format!(r"(?{flags}-u:\b{{start}}{}\b{{end}})", regex::escape(value));
                    values.push(pattern.into());
                    return Ok(format!("query_phrase(?, {column})"));
                }
                values.push(value.to_owned().into());
                let (left, right) = if case_sensitive.unwrap_or_default() {
                    (column.to_owned(), "?")
                } else {
                    (format!("lower({column})"), "lower(?)")
                };
                match self {
                    Self::Equals { .. }
                        if matches!(
                            field.mode,
                            Mode::LineLabel
                                | Mode::SymbolList
                                | Mode::IdList
                                | Mode::WordList
                                | Mode::ExternalIdList
                        ) =>
                    {
                        format!(
                            "instr(char(10) || {left} || char(10), char(10) || {right} || char(10)) > 0"
                        )
                    }
                    Self::Equals { .. } => {
                        let collation = if case_sensitive.unwrap_or_default() {
                            ""
                        } else {
                            " COLLATE NOCASE"
                        };
                        format!("{column} = ?{collation}")
                    }
                    Self::Prefix { .. } => format!("instr({left}, {right}) = 1"),
                    Self::Contains { .. } => format!("instr({left}, {right}) > 0"),
                    _ => unreachable!("only text predicates reach this branch"),
                }
            }
        };
        Ok(condition)
    }
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Join {
    And,
    Or,
    ButNot,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Clause {
    /// Field selector from list_options for the chosen data class.
    pub field: String,
    pub predicate: Predicate,
    /// Required on every clause after the first. Conditions combine from left to right.
    pub join: Option<Join>,
}

pub(crate) fn uses_expression(clauses: Option<&[Clause]>) -> bool {
    clauses.is_some_and(|clauses| {
        clauses
            .iter()
            .any(|clause| clause.field == query_expression::FIELD)
    })
}

pub(crate) fn invalid(arg: &'static str, message: impl Into<String>) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
}

fn validate_id(value: &str, prefix: Option<&str>, argument: &'static str) -> ToolResult<()> {
    let id = value.as_bytes();
    if !(11..=14).contains(&id.len())
        || !id[..2].eq_ignore_ascii_case(b"FB")
        || !id[2..4].iter().all(u8::is_ascii_alphabetic)
        || !id[4..].iter().all(u8::is_ascii_digit)
        || prefix.is_some_and(|prefix| !id[..4].eq_ignore_ascii_case(prefix.as_bytes()))
    {
        return Err(invalid(
            argument,
            format!("expected a {} identifier", prefix.unwrap_or("FlyBase")),
        ));
    }
    Ok(())
}

pub(crate) struct Query {
    expression: String,
    values: Vec<Value>,
}

impl Query {
    fn new(
        catalog: &QueryRecords,
        class: RecordClass,
        species: Option<&str>,
        clauses: Option<&[Clause]>,
        within_ids: Option<&[String]>,
    ) -> ToolResult<Self> {
        let clauses = match clauses {
            Some(clauses) if (1..=MAX_CLAUSES).contains(&clauses.len()) => clauses,
            None if within_ids.is_some() => &[],
            _ => {
                return Err(invalid(
                    "clauses",
                    format!("provide 1–{MAX_CLAUSES} conditions or a selected ID list"),
                ));
            }
        };
        let mut values = vec![class.key().to_owned().into()];
        let mut filter = "data_class = ?".to_owned();
        let uses_expression = uses_expression(Some(clauses));
        let mut expression_species = None;
        if let Some(species) = species {
            match catalog.species_scope(class, species, uses_expression) {
                SpeciesScope::ReleaseMembership => {
                    filter.push_str(" AND species = ? AND species_member = 1");
                    values.push(species.to_owned().into());
                }
                SpeciesScope::NoClassMembers | SpeciesScope::NoReleaseIndex => {
                    filter.push_str(" AND 0");
                }
                SpeciesScope::ExpressionMembership => expression_species = Some(species),
                SpeciesScope::AllRecords
                | SpeciesScope::ReferenceExempt
                | SpeciesScope::ConstructExempt => (),
            }
        }
        if let Some(ids) = within_ids {
            if !(1..=MAX_WITHIN_IDS).contains(&ids.len()) {
                return Err(invalid(
                    "within_ids",
                    format!("provide 1–{MAX_WITHIN_IDS} selected identifiers"),
                ));
            }
            let mut selected = BTreeSet::new();
            for id in ids {
                selected.insert(class.canonical_id(id.trim(), "within_ids")?);
            }
            let parameters = vec!["?"; selected.len()].join(", ");
            filter.push_str(&format!(" AND id IN ({parameters})"));
            values.extend(selected.into_iter().map(Value::Text));
        }
        // With no union, a positive primary-ID equality bounds every surviving
        // record. Use that same key in secondary field lookups as well.
        let pinned_id = if clauses.iter().any(|c| matches!(c.join, Some(Join::Or))) {
            None
        } else {
            clauses.iter().find_map(|clause| match &clause.predicate {
                Predicate::Equals {
                    value: Operand::Text(value),
                    ..
                } if clause.field == "id" && !matches!(clause.join, Some(Join::ButNot)) => {
                    class.canonical_id(value.trim(), "clauses").ok()
                }
                _ => None,
            })
        };
        if let Some(id) = pinned_id.as_deref() {
            filter.push_str(" AND id = ?");
            values.push(id.to_owned().into());
        }
        let mut expression = String::new();
        for (index, clause) in clauses.iter().enumerate() {
            let field = catalog.field(class, &clause.field, "clauses")?;
            if field.key == GBROWSE_EXON_COUNT && species != Some("Dmel") {
                return Err(invalid(
                    "species",
                    "use species Dmel for gbrowse_exon_count, including with within_ids",
                ));
            }
            let mut condition = if field.base
                || matches!(field.mode, Mode::GoTerm | Mode::ExpressionStatement)
            {
                clause.predicate.condition(
                    class,
                    field,
                    field.key,
                    &mut values,
                    expression_species,
                )?
            } else {
                values.push(field.key.to_owned().into());
                let (present, absent, matches) = if let Some(id) = pinned_id.as_deref() {
                    values.push(id.to_owned().into());
                    (
                        "id IN",
                        "id NOT IN",
                        "SELECT record_id FROM named_values WHERE field=? AND record_id=?"
                            .to_owned(),
                    )
                } else if within_ids.is_some() {
                    (
                        "EXISTS",
                        "NOT EXISTS",
                        "SELECT 1 FROM named_values WHERE field=? AND record_id=records.id"
                            .to_owned(),
                    )
                } else {
                    let prefixes = class.id_prefixes();
                    for &prefix in prefixes {
                        values.extend([prefix.to_owned().into(), format!("{prefix}:").into()]);
                    }
                    let ranges =
                        vec!["(record_id>=? AND record_id<?)"; prefixes.len()].join(" OR ");
                    (
                        "id IN",
                        "id NOT IN",
                        format!("SELECT record_id FROM named_values WHERE field=? AND ({ranges})"),
                    )
                };
                match clause.predicate {
                    Predicate::IsNull => format!("{absent} ({matches})"),
                    Predicate::IsNotNull => format!("{present} ({matches})"),
                    _ => {
                        let predicate =
                            clause
                                .predicate
                                .condition(class, field, "value", &mut values, None)?;
                        format!("{present} ({matches} AND ({predicate}))")
                    }
                }
            };
            // Named fields apply their inline species filter before combining
            // with expression predicates. Expression uses the website index,
            // which also admits engineered alleles under Dmel.
            if let Some(species) = expression_species
                && field.mode != Mode::ExpressionStatement
            {
                condition = format!("({condition}) AND species = ? AND species_member = 1");
                values.push(species.to_owned().into());
            }
            let combine = match (&clause.join, index) {
                (None, 0) => {
                    expression = condition;
                    continue;
                }
                (Some(Join::And), 1..) => "AND",
                (Some(Join::Or), 1..) => "OR",
                (Some(Join::ButNot), 1..) => "AND NOT",
                _ => {
                    return Err(invalid(
                        "clauses",
                        "omit join on the first clause and specify it on later clauses",
                    ));
                }
            };
            // SQL nulls represent records outside this clause's membership.
            expression = format!("({expression}) {combine} COALESCE(({condition}), 0)");
        }
        if !expression.is_empty() {
            filter.push_str(&format!(" AND ({expression})"));
        }
        Ok(Self {
            expression: filter,
            values,
        })
    }

    fn page(self, db: &Connection, limit: i64, offset: i64) -> Result<(i64, Vec<String>)> {
        // Count and page one ordered scan. Decode only the requested IDs.
        let mut statement = db.prepare(&format!(
            "SELECT id FROM records WHERE {} ORDER BY id",
            self.expression
        ))?;
        let mut rows = statement.query(params_from_iter(self.values))?;
        let mut total = 0;
        let mut page = Vec::new();
        while let Some(row) = rows.next()? {
            if (offset..offset + limit).contains(&total) {
                page.push(row.get(0)?);
            }
            total += 1;
        }
        Ok((total, page))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct DictionaryInfo {
    pub(crate) available: i64,
    pub(crate) source_total: i64,
}

#[derive(Serialize)]
pub(crate) struct DictionaryEntry {
    value: String,
    occurrences: i64,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SpeciesScope {
    AllRecords,
    ReleaseMembership,
    ReferenceExempt,
    ConstructExempt,
    NoClassMembers,
    NoReleaseIndex,
    ExpressionMembership,
}

pub(crate) const WEBSITE_SPECIES: &str =
    include_str!("../../data/query_records_website_species.txt");

pub(crate) struct QueryRecords {
    records: [Arc<Mutex<Connection>>; 2],
    dictionary: Arc<Mutex<Connection>>,
    species: BTreeMap<RecordClass, Vec<String>>,
    named_scope_members: BTreeMap<RecordClass, Vec<String>>,
    website_species_indexes: BTreeMap<String, bool>,
    fields: BTreeMap<RecordClass, Vec<Field>>,
    known: BTreeSet<(String, String)>,
    dictionaries: BTreeMap<(String, String), DictionaryInfo>,
}

impl QueryRecords {
    pub(crate) fn load(path: &Path, release: &str, expression_path: Option<&Path>) -> Result<Self> {
        let db = super::sealed_sqlite::open(path)?;
        let metadata = |key: &str| {
            db.query_row("SELECT value FROM metadata WHERE key = ?", [key], |row| {
                row.get::<_, String>(0)
            })
        };
        ensure!(
            metadata("schema")? == "4" && metadata("release")? == release,
            "incompatible query records release or schema"
        );
        for class in RecordClass::ALL {
            let metadata_key = format!("{}_rows", class.key());
            let count: i64 = db.query_row(
                "SELECT count(*) FROM records WHERE data_class = ?",
                [class.key()],
                |row| row.get(0),
            )?;
            ensure!(
                count > 0 && metadata(metadata_key.as_str())?.parse::<i64>()? == count,
                "incomplete query records class {}",
                class.key()
            );
        }
        let mut fields = load_fields(&db)?;
        if has_go_catalog(&db)? {
            fields.entry(RecordClass::Gene).or_default().push(Field {
                key: "go_term",
                label: "Gene Ontology term membership".into(),
                website_field: "go-id".into(),
                mode: Mode::GoTerm,
                base: false,
                dictionary: false,
            });
        }
        let expression_uri = expression_path
            .map(super::sealed_sqlite::immutable_uri)
            .transpose()?;
        if let Some(uri) = &expression_uri {
            query_expression::attach(&db, uri)?;
            let species_digest = metadata("species_filter_sha256")
                .context("expression statement queries require a release species source in the named query records index")?;
            query_expression::validate(&db, release, &species_digest)?;
            for class in query_expression::CLASSES {
                fields.entry(class).or_default().push(Field {
                    key: query_expression::FIELD,
                    label: "Curated expression statement".into(),
                    website_field: "expression-id".into(),
                    mode: Mode::ExpressionStatement,
                    base: false,
                    dictionary: false,
                });
            }
        }
        if let Some(field) = gbrowse_exon_count_field(&db)? {
            fields.entry(RecordClass::Gene).or_default().push(field);
        }
        let known = db
            .prepare("SELECT data_class, selector FROM known_fields")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let website_species_indexes: BTreeMap<String, bool> = db
            .prepare("SELECT name, has_index FROM website_species")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        ensure!(
            website_species_indexes.len() == WEBSITE_SPECIES.lines().count()
                && WEBSITE_SPECIES
                    .lines()
                    .all(|name| website_species_indexes.contains_key(name)),
            "incomplete QueryBuilder website species options"
        );
        let mut species = BTreeMap::new();
        let mut named_scope_members = BTreeMap::new();
        for class in RecordClass::ALL {
            let names = db
                .prepare(
                    "SELECT DISTINCT species FROM records
                WHERE data_class = ? AND species_member = 1 AND species IS NOT NULL
                  ORDER BY species COLLATE NOCASE",
                )?
                .query_map([class.key()], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if class.uses_website_species_choices() {
                species.insert(class, WEBSITE_SPECIES.lines().map(str::to_owned).collect());
                named_scope_members.insert(class, names);
            } else {
                species.insert(class, names);
            }
        }
        let dictionaries: BTreeMap<_, _> = db
            .prepare(
                "SELECT c.data_class, c.field, c.available, c.source_total, count(d.ordinal)
             FROM dictionary_catalog c
             LEFT JOIN dictionary d ON c.data_class = d.data_class AND c.field = d.field
             GROUP BY c.data_class, c.field",
            )?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    DictionaryInfo {
                        available: row.get(2)?,
                        source_total: row.get(3)?,
                    },
                    row.get::<_, i64>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(|(class, field, info, count)| {
                ensure!(
                    count > 0 && count == info.available && count <= info.source_total,
                    "invalid query dictionary {class}/{field}"
                );
                Ok(((class, field), info))
            })
            .collect::<Result<_>>()?;
        ensure!(
            dictionaries.len()
                == fields
                    .values()
                    .flatten()
                    .filter(|field| field.dictionary)
                    .count(),
            "incomplete query dictionary catalog"
        );
        for (&class, fields) in &fields {
            for field in fields {
                ensure!(
                    dictionaries.contains_key(&(class.key().to_owned(), field.key.to_owned()))
                        == field.dictionary,
                    "incorrect query dictionary availability for {}/{}",
                    class.key(),
                    field.key
                );
            }
        }
        let other_reader = super::sealed_sqlite::open(path)?;
        if let Some(uri) = &expression_uri {
            query_expression::attach(&other_reader, uri)?;
        }
        let records = [db, other_reader];
        for db in &records {
            configure_record_reader(db)?;
        }
        let dictionary = Arc::new(Mutex::new(super::sealed_sqlite::open(path)?));
        Ok(Self {
            records: records.map(|db| Arc::new(Mutex::new(db))),
            dictionary,
            species,
            named_scope_members,
            website_species_indexes,
            fields,
            known,
            dictionaries,
        })
    }

    pub(crate) fn species(&self, class: RecordClass) -> &[String] {
        &self.species[&class]
    }

    pub(crate) fn canonical_species(
        &self,
        class: RecordClass,
        species: &str,
        expression: bool,
    ) -> Option<&str> {
        if expression {
            return WEBSITE_SPECIES
                .lines()
                .find(|name| name.eq_ignore_ascii_case(species));
        }
        self.species(class)
            .iter()
            .find(|name| name.eq_ignore_ascii_case(species))
            .map(String::as_str)
    }

    pub(crate) fn species_scope(
        &self,
        class: RecordClass,
        species: &str,
        expression: bool,
    ) -> SpeciesScope {
        if species == "all" {
            return SpeciesScope::AllRecords;
        }
        if expression || class.uses_website_species_choices() {
            if !self
                .website_species_indexes
                .get(species)
                .copied()
                .unwrap_or_default()
            {
                return SpeciesScope::NoReleaseIndex;
            }
            if class == RecordClass::Reference {
                return SpeciesScope::ReferenceExempt;
            }
            if class == RecordClass::Construct {
                return SpeciesScope::ConstructExempt;
            }
            if expression {
                return SpeciesScope::ExpressionMembership;
            }
            if !self.named_scope_members[&class]
                .iter()
                .any(|name| name == species)
            {
                return SpeciesScope::NoClassMembers;
            }
        }
        SpeciesScope::ReleaseMembership
    }

    pub(crate) fn fields(&self, class: RecordClass) -> &[Field] {
        &self.fields[&class]
    }

    pub(crate) fn supports_expression(&self, class: RecordClass) -> bool {
        self.fields(class)
            .iter()
            .any(|field| field.mode == Mode::ExpressionStatement)
    }

    pub(crate) fn field(
        &self,
        class: RecordClass,
        key: &str,
        argument: &'static str,
    ) -> ToolResult<&Field> {
        if key == query_expression::FIELD && query_expression::CLASSES.contains(&class) {
            if argument == "dictionary" {
                return Err(invalid(
                    argument,
                    "no website dictionary is available for this class and field",
                ));
            }
            if !self.supports_expression(class) {
                return Err(ToolError::BackendUnavailable {
                    tool: TOOL,
                    message: "the release expression statement index is unavailable".into(),
                });
            }
        }
        if key.is_empty()
            || key.len() > 128
            || !key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(invalid(argument, "use a field selector from list_options"));
        }
        self.fields(class)
            .iter()
            .find(|field| field.key == key)
            .ok_or_else(|| {
                if self
                    .known
                    .contains(&(class.key().to_owned(), key.to_owned()))
                {
                    invalid(
                        argument,
                        format!(
                            "{key} is a website field without a supported {} predicate",
                            class.key()
                        ),
                    )
                } else {
                    invalid(argument, format!("unknown {} field {key}", class.key()))
                }
            })
    }

    pub(crate) fn compile(
        &self,
        class: RecordClass,
        species: Option<&str>,
        clauses: Option<&[Clause]>,
        within_ids: Option<&[String]>,
    ) -> ToolResult<Query> {
        Query::new(self, class, species, clauses, within_ids)
    }

    pub(crate) fn dictionary_info(
        &self,
        class: RecordClass,
        field: &str,
    ) -> Option<DictionaryInfo> {
        self.dictionaries
            .get(&(class.key().to_owned(), field.to_owned()))
            .copied()
    }

    pub(crate) async fn records_page(
        &self,
        query: Query,
        limit: i64,
        offset: i64,
    ) -> ToolResult<(i64, Vec<String>)> {
        let readers = self.records.clone();
        read(
            async move {
                tokio::select! {
                    reader = readers[0].clone().lock_owned() => reader,
                    reader = readers[1].clone().lock_owned() => reader,
                }
            },
            EXECUTION_BUDGET,
            move |db| query.page(db, limit, offset),
        )
        .await
    }

    pub(crate) async fn dictionary_page(
        &self,
        class: RecordClass,
        field: String,
        limit: i64,
        offset: i64,
    ) -> ToolResult<Vec<DictionaryEntry>> {
        read(
            self.dictionary.clone().lock_owned(),
            EXECUTION_BUDGET,
            move |db| {
                let values = params![class.key(), field, limit, offset];
                let mut statement = db.prepare_cached(
                    "SELECT value, occurrences FROM dictionary
                 WHERE data_class = ? AND field = ? ORDER BY ordinal LIMIT ? OFFSET ?",
                )?;
                let entries = statement
                    .query_map(values, |row| {
                        Ok(DictionaryEntry {
                            value: row.get(0)?,
                            occurrences: row.get(1)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(entries)
            },
        )
        .await
    }
}

fn gbrowse_exon_count_field(db: &Connection) -> Result<Option<Field>> {
    let field = db
        .query_row(
            "SELECT label, website_field, record_count FROM field_catalog
             WHERE data_class='gene' AND selector=?",
            [GBROWSE_EXON_COUNT],
            |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)?)),
        )
        .optional()?;
    let source_pin: Option<String> = db
        .query_row(
            "SELECT value FROM metadata WHERE key='gbrowse_exon_catalog_sha256'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let (actual, valid): (i64, i64) = db.query_row(
        "SELECT count(*), count(CASE WHEN typeof(value)='integer' AND value BETWEEN 1 AND 2147483647 THEN 1 END)
         FROM named_values WHERE field=?",
        [GBROWSE_EXON_COUNT],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let Some((label, website_field, expected)) = field else {
        ensure!(
            source_pin.is_none() && actual == 0,
            "incomplete GBrowse gene exon-count field"
        );
        return Ok(None);
    };
    let pinned = source_pin.is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    });
    ensure!(
        pinned
            && website_field == "gbrowse-exonn"
            && actual > 0
            && actual == expected
            && actual == valid,
        "incomplete GBrowse gene exon-count field"
    );
    Ok(Some(Field {
        key: GBROWSE_EXON_COUNT,
        website_field,
        label,
        mode: Mode::Numeric,
        base: false,
        dictionary: false,
    }))
}

fn has_go_catalog(db: &Connection) -> Result<bool> {
    let metadata = |key: &str| {
        db.query_row("SELECT value FROM metadata WHERE key=?", [key], |row| {
            row.get::<_, String>(0)
        })
    };
    let Some(schema) = metadata("go_query_schema").optional()? else {
        return Ok(false);
    };
    ensure!(schema == "1", "incompatible QueryBuilder GO catalog schema");
    for (key, sql) in [
        ("go_gene_pairs", "SELECT count(*) FROM go_genes"),
        ("go_tree_edges", "SELECT count(*) FROM go_children"),
    ] {
        let count: i64 = db.query_row(sql, [], |row| row.get(0))?;
        ensure!(
            count > 0 && metadata(key)?.parse::<i64>()? == count,
            "incomplete QueryBuilder GO catalog"
        );
    }
    Ok(true)
}

fn configure_record_reader(db: &Connection) -> rusqlite::Result<()> {
    db.pragma_update(None, "query_only", true)?;
    db.create_scalar_function(
        "query_phrase",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let pattern = ctx.get_or_create_aux(0, |value| -> Result<_, rusqlite::Error> {
                Regex::new(value.as_str()?)
                    .map_err(|error| rusqlite::Error::UserFunctionError(error.into()))
            })?;
            Ok(ctx
                .get_raw(1)
                .as_str_or_null()?
                .is_some_and(|value| pattern.is_match(value)))
        },
    )
}

async fn read<T: Send + 'static>(
    reader: impl Future<Output = OwnedMutexGuard<Connection>> + Send + 'static,
    budget: Duration,
    query: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
) -> ToolResult<T> {
    let deadline = Instant::now() + budget;
    let async_deadline = tokio::time::Instant::from_std(deadline);
    let handle = tokio::runtime::Handle::current();
    let (caller, mut cancelled) = oneshot::channel::<()>();

    // A blocking-pool queue entry holds no reader. A dropped caller closes the
    // channel, which skips pending SQL and interrupts a running statement.
    let worker = tokio::task::spawn_blocking(move || {
        if Instant::now() >= deadline {
            return Err(execution_limit());
        }
        let mut db = handle.block_on(async {
            tokio::select! {
                biased;
                _ = &mut cancelled => Err(execution_limit()),
                lease = tokio::time::timeout_at(async_deadline, reader) =>
                    lease.map_err(|_| execution_limit()),
            }
        })?;
        if Instant::now() >= deadline
            || cancelled.try_recv() == Err(oneshot::error::TryRecvError::Closed)
        {
            return Err(execution_limit());
        }
        db.progress_handler(
            1000,
            Some(move || {
                Instant::now() >= deadline
                    || cancelled.try_recv() == Err(oneshot::error::TryRecvError::Closed)
            }),
        )
        .map_err(backend_error)?;
        let result = query(&db);
        db.progress_handler(0, None::<fn() -> bool>)
            .map_err(backend_error)?;
        result.map_err(query_error)
    });
    let result = tokio::time::timeout_at(async_deadline, worker)
        .await
        .map_err(|_| execution_limit())?
        .map_err(backend_error)?;
    drop(caller);
    result
}

fn execution_limit() -> ToolError {
    ToolError::LimitExceeded {
        tool: TOOL,
        message: "query exceeded the execution budget. Narrow the predicates or use within_ids"
            .into(),
    }
}

fn query_error(error: anyhow::Error) -> ToolError {
    if matches!(
        error.downcast_ref::<rusqlite::Error>(),
        Some(rusqlite::Error::SqliteFailure(code, _))
            if code.code == rusqlite::ErrorCode::OperationInterrupted
    ) {
        return execution_limit();
    }
    backend_error(error)
}

fn backend_error(error: impl std::fmt::Display) -> ToolError {
    tracing::error!(tool = TOOL, %error, "query records index error");
    ToolError::BackendUnavailable {
        tool: TOOL,
        message: "query records data could not be read".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partially_installed_gbrowse_counts_are_rejected() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../../data/query_records_schema.sql"))
            .unwrap();
        db.execute_batch("INSERT INTO named_values VALUES ('FBgn0000055','gbrowse_exon_count',6);")
            .unwrap();
        assert!(gbrowse_exon_count_field(&db).is_err());
    }

    #[tokio::test]
    async fn over_budget_scan_is_interrupted_and_reader_recovers() {
        let reader = Arc::new(Mutex::new(Connection::open_in_memory().unwrap()));
        let result = read(
            reader.clone().lock_owned(),
            Duration::from_millis(10),
            |db| {
                Ok(db.query_row(
                    "WITH RECURSIVE t(n) AS (
                     VALUES(0) UNION ALL SELECT n + 1 FROM t WHERE n < 100000000
                 ) SELECT sum(n) FROM t",
                    [],
                    |row| row.get::<_, i64>(0),
                )?)
            },
        )
        .await;
        assert!(
            matches!(result, Err(ToolError::LimitExceeded { .. })),
            "{result:?}"
        );
        let value = read(reader.lock_owned(), EXECUTION_BUDGET, |db| {
            Ok(db.query_row("SELECT 7", [], |row| row.get::<_, i64>(0))?)
        })
        .await;
        assert_eq!(value.unwrap(), 7);
    }

    #[test]
    fn expired_worker_queue_skips_sql_without_retaining_a_reader() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .max_blocking_threads(1)
            .build()
            .unwrap();
        rt.block_on(async {
            let reader = Arc::new(Mutex::new(Connection::open_in_memory().unwrap()));
            let (started, running) = oneshot::channel();
            let (release, held) = std::sync::mpsc::channel();
            let occupied = tokio::task::spawn_blocking(move || {
                started.send(()).unwrap();
                held.recv().unwrap();
            });
            running.await.unwrap();

            let query_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let called = query_called.clone();
            let result = read(
                reader.clone().lock_owned(),
                Duration::from_millis(20),
                move |_| {
                    called.store(true, std::sync::atomic::Ordering::Relaxed);
                    Ok(())
                },
            )
            .await;
            let reader_available = reader.try_lock().is_ok();
            release.send(()).unwrap();
            occupied.await.unwrap();
            assert!(matches!(result, Err(ToolError::LimitExceeded { .. })));
            assert!(
                reader_available,
                "an expired queued request holds no reader"
            );
            let value = read(reader.lock_owned(), EXECUTION_BUDGET, |db| {
                Ok(db.query_row("SELECT 7", [], |row| row.get::<_, i64>(0))?)
            })
            .await;
            assert_eq!(value.unwrap(), 7);
            assert!(!query_called.load(std::sync::atomic::Ordering::Relaxed));
        });
    }
}
