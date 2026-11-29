//! Translate the supported single-class subset of the native file into ordinary typed predicates.
use super::{Document, Line, Setting};
use crate::{
    backends::query_records::{
        Clause, Field, Join, MAX_CLAUSES, Operand, Predicate, QueryRecords, RecordClass, invalid,
    },
    error::{ToolError, ToolResult},
};

pub(crate) struct Query {
    pub class: RecordClass,
    pub species: String,
    pub clauses: Vec<Clause>,
}

fn unsupported(message: impl Into<String>) -> ToolError {
    invalid("saved_query.run", message)
}

pub(crate) fn compile(text: &str, backend: &QueryRecords) -> ToolResult<Query> {
    let document = Document::open(text)?;
    let (mut target, mut species) = (None, None);
    for line in &document.lines {
        if let Line::Setting { name, value } = line {
            let slot = match name {
                Setting::Target => &mut target,
                Setting::Species => &mut species,
                _ => continue,
            };
            if slot.replace(value.as_str()).is_some() {
                return Err(unsupported(
                    "run requires a single target and species setting",
                ));
            }
        }
    }
    let target = target.unwrap_or("fbgn");
    let species = species.unwrap_or("Dmel");
    if !species
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(unsupported("run requires a complete website species code"));
    }
    if !target.bytes().all(|b| b.is_ascii_lowercase()) {
        return Err(unsupported(
            "run requires the lowercase website target code",
        ));
    }
    let class = RecordClass::from_website_target(target)
        .ok_or_else(|| unsupported("the target class has no release query index"))?;
    let mut clauses = Vec::new();
    for (index, line) in document.lines.iter().enumerate() {
        let Line::Segment {
            join,
            source,
            field,
            value,
            case_flag,
            label,
        } = line
        else {
            continue;
        };
        // readQueryData drops this exact empty editor row.
        if [join, source, field, label, value]
            .iter()
            .all(|s| s.as_str() == "-")
            && case_flag == "no"
        {
            continue;
        }
        if clauses.len() == MAX_CLAUSES {
            return Err(unsupported("run supports one to eight segments"));
        }
        let make_err = |msg: &str| unsupported(format!("line {}: {msg}", index + 1));
        if source != target {
            return Err(make_err(
                "cross-class and specialized source segments require website QueryBuilder",
            ));
        }
        let (prefix, name) = field.split_once('-').unwrap_or((source, field));
        if prefix != target {
            return Err(make_err("field and target must have the same record class"));
        }
        // Native field identifiers are case sensitive. An unrecognized selector must not fall back to another field.
        let mut fields = backend
            .fields(class)
            .iter()
            .filter(|f| f.website_field == name);
        let metadata = fields
            .next()
            .ok_or_else(|| make_err("field has no supported typed selector in this class"))?;
        if fields.next().is_some() {
            return Err(make_err(
                "field has multiple typed selectors; choose the intended selector in a regular record query",
            ));
        }
        let join = match join.as_str() {
            "AND" => Join::And,
            "OR" => Join::Or,
            "BUT NOT" => Join::ButNot,
            _ => return Err(make_err("complete the segment's join before running")),
        };
        if clauses.is_empty() && !matches!(join, Join::And) {
            return Err(make_err("the first completed segment must use AND"));
        }
        let sensitive = match case_flag.as_str() {
            "yes" => true,
            "no" => false,
            _ => return Err(make_err("complete the segment's case flag before running")),
        };
        let predicate = predicate(
            metadata,
            value.trim_matches(|c: char| c.is_ascii_whitespace()),
            sensitive,
        )
        .map_err(make_err)?;
        clauses.push(Clause {
            field: metadata.key.into(),
            predicate,
            join: (!clauses.is_empty()).then_some(join),
        });
    }
    if clauses.is_empty() {
        return Err(unsupported("run needs at least one completed segment"));
    }
    Ok(Query {
        class,
        species: species.into(),
        clauses,
    })
}

fn predicate(field: &Field, value: &str, sensitive: bool) -> Result<Predicate, &'static str> {
    let ops = field.operators();
    if value.eq_ignore_ascii_case("IS NULL") && ops.contains(&"is_null") {
        return Ok(Predicate::IsNull);
    }
    if value.eq_ignore_ascii_case("IS NOT NULL") && ops.contains(&"is_not_null") {
        return Ok(Predicate::IsNotNull);
    }
    if matches!(field.kind(), "integer" | "number") {
        return number(value)
            .ok_or("use a signed 32-bit integer, a < or > comparison, or an ascending inclusive range for this numeric field");
    }
    let literal = !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric());
    if literal && (field.key == "id" || field.key == "symbol" && field.kind() == "symbol") {
        return Ok(Predicate::Equals {
            value: Operand::Text(value.into()),
            case_sensitive: Some(sensitive),
        });
    }
    Err(
        "run supports primary IDs, simple alphanumeric current symbols, integer comparisons and supported NULL conditions; use website QueryBuilder for this expression",
    )
}

fn number(value: &str) -> Option<Predicate> {
    use regex::Regex;
    use std::sync::LazyLock;
    // Keep the website's greedy range separator. In particular, 2--3 is the range 2 to 3.
    static RANGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(-?[0-9]+) *(?:\.{2,}|-+) *(-?[0-9]+)$").unwrap());
    fn integer(value: &str) -> Option<i32> {
        let digits = value.strip_prefix('-').unwrap_or(value);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            value.parse().ok()
        } else {
            None
        }
    }
    if let Some(n) = value.strip_prefix('<').or_else(|| value.strip_suffix('<')) {
        return Some(Predicate::LessThan {
            value: integer(n.trim_matches(' '))?,
        });
    }
    if let Some(n) = value.strip_prefix('>').or_else(|| value.strip_suffix('>')) {
        return Some(Predicate::GreaterThan {
            value: integer(n.trim_matches(' '))?,
        });
    }
    if let Some(c) = RANGE.captures(value) {
        let (min, max) = (integer(&c[1])?, integer(&c[2])?);
        return (min <= max).then_some(Predicate::Between { min, max });
    }
    Some(Predicate::Equals {
        value: Operand::Integer(integer(value)?),
        case_sensitive: None,
    })
}
