use super::query_records::{RecordClass, invalid};
use crate::error::ToolResult;
use anyhow::{Result, ensure};
use rusqlite::{Connection, types::Value};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use url::Url;

pub(super) const FIELD: &str = "expression_context";

pub(super) const CLASSES: [RecordClass; 4] = [
    RecordClass::Gene,
    RecordClass::Allele,
    RecordClass::Insertion,
    RecordClass::Construct,
];

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExpressionTerms {
    /// Canonical developmental stage accession from the expression statement.
    pub stage: Option<String>,
    /// Canonical FBcv qualifier accession for the developmental stage.
    pub stage_qualifier: Option<String>,
    /// Canonical FBbt body part or tissue accession.
    pub anatomy: Option<String>,
    /// Canonical FBcv or MI qualifier accession for the body part or tissue.
    pub anatomy_qualifier: Option<String>,
    /// Canonical subcellular location accession from the expression statement.
    pub subcellular: Option<String>,
    /// Canonical FBcv or MI qualifier accession for the subcellular location.
    pub subcellular_qualifier: Option<String>,
    /// Canonical MI or FBcv accession for a recorded expression assay.
    pub assay: Option<String>,
}

impl ExpressionTerms {
    pub(super) fn condition(
        &self,
        species: Option<&str>,
        values: &mut Vec<Value>,
    ) -> ToolResult<String> {
        let terms = [
            ("stage", &self.stage, &["FBdv", "FBbt", "GO"][..]),
            ("stage_qualifier", &self.stage_qualifier, &["FBcv"]),
            ("anatomy", &self.anatomy, &["FBbt"]),
            (
                "anatomy_qualifier",
                &self.anatomy_qualifier,
                &["FBcv", "MI"],
            ),
            ("subcellular", &self.subcellular, &["GO", "FBbt", "SO"]),
            (
                "subcellular_qualifier",
                &self.subcellular_qualifier,
                &["FBcv", "MI"],
            ),
            ("assay", &self.assay, &["MI", "FBcv"]),
        ];
        let mut selections = Vec::new();
        for (index, (field, accession, allowed)) in terms.into_iter().enumerate() {
            let Some(accession) = accession.as_deref() else {
                continue;
            };
            if !valid_accession(accession, allowed) {
                return Err(invalid(
                    "clauses",
                    format!(
                        "expression {field} requires a canonical {} accession",
                        allowed.join(" or ")
                    ),
                ));
            }
            selections
                .push("SELECT statement FROM qb_expression.terms WHERE position=? AND accession=?");
            values.extend([((index + 1) as i64).into(), accession.to_owned().into()]);
        }
        if selections.is_empty() {
            return Err(invalid("clauses", "provide at least one expression term"));
        }
        let mut condition = format!(
            "id IN (SELECT id FROM qb_expression.hits WHERE statement IN ({}))",
            selections.join(" INTERSECT ")
        );
        if let Some(species) = species {
            condition
                .push_str(" AND id IN (SELECT id FROM qb_expression.membership WHERE species=?)");
            values.push(species.to_owned().into());
        }
        Ok(condition)
    }
}

fn valid_accession(accession: &str, allowed: &[&str]) -> bool {
    let Some((namespace, digits)) = accession.split_once(':') else {
        return false;
    };
    let width = match namespace {
        "FBbt" | "FBdv" => 8,
        "MI" => 4,
        _ => 7,
    };
    allowed.contains(&namespace)
        && digits.len() == width
        && digits.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn attach(db: &Connection, uri: &Url) -> Result<()> {
    db.execute("ATTACH DATABASE ? AS qb_expression", [uri.as_str()])?;
    Ok(())
}

pub(super) fn validate(db: &Connection, release: &str, species_digest: &str) -> Result<()> {
    let metadata = |key: &str| {
        db.query_row(
            "SELECT value FROM qb_expression.metadata WHERE key=?",
            [key],
            |row| row.get::<_, String>(0),
        )
    };
    ensure!(
        metadata("schema")? == "1"
            && metadata("release")? == release
            && metadata("complete")? == "true"
            && metadata("species_filter_sha256")? == species_digest,
        "incompatible expression statement catalog or species source"
    );
    for table in ["terms", "hits", "record_ids", "membership"] {
        let count: i64 = db.query_row(
            &format!("SELECT count(*) FROM qb_expression.{table}"),
            [],
            |row| row.get(0),
        )?;
        ensure!(
            count > 0 && metadata(&format!("{table}_rows"))?.parse::<i64>()? == count,
            "incomplete expression statement catalog table {table}"
        );
    }
    let statements: i64 = db.query_row(
        "SELECT count(DISTINCT statement) FROM qb_expression.terms",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        metadata("statement_count")?.parse::<i64>()? == statements,
        "incomplete expression terms"
    );
    let orphan_statement: bool = db.query_row(
        "SELECT EXISTS(
            SELECT statement FROM qb_expression.hits
            EXCEPT SELECT statement FROM qb_expression.terms
        )",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        !orphan_statement,
        "expression hit without indexed statement terms"
    );
    let invalid_records: i64 = db.query_row(
        "SELECT count(*) FROM qb_expression.record_ids e
         LEFT JOIN main.records r ON r.id=e.id
         WHERE r.id IS NULL OR e.data_class<>r.data_class
           OR e.data_class NOT IN ('gene','allele','insertion','construct')",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        invalid_records == 0,
        "expression results do not match the named-record catalog"
    );
    let orphan: bool = db.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM qb_expression.hits h
            WHERE NOT EXISTS (SELECT 1 FROM qb_expression.record_ids r WHERE r.id=h.id)
            UNION ALL
            SELECT 1 FROM qb_expression.membership m
            WHERE NOT EXISTS (
                SELECT 1 FROM qb_expression.record_ids r WHERE r.id=m.id AND r.data_class<>'construct'
            )
        )",
        [],
        |row| row.get(0),
    )?;
    ensure!(!orphan, "orphan expression result or species membership");
    for class in CLASSES {
        let present: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM qb_expression.record_ids WHERE data_class=?)",
            [class.key()],
            |row| row.get(0),
        )?;
        ensure!(present, "empty expression result class {}", class.key());
    }
    Ok(())
}
