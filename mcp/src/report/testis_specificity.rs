use super::SectionCtx;
use crate::error::{ToolError, ToolResult};
use serde_json::{Value, json};

pub(crate) async fn testis_specificity(ctx: &SectionCtx) -> ToolResult<Value> {
    let rows = ctx
        .query("report/gene/testis_specificity", &[&ctx.id])
        .await?;
    format_score(ctx.tool, rows.iter().map(|row| row.get("score")))
}

fn format_score<'a>(
    tool: &'static str,
    mut scores: impl Iterator<Item = Option<&'a str>>,
) -> ToolResult<Value> {
    let score = match (scores.next(), scores.next()) {
        (None, None) => return Ok(Value::Null),
        (Some(Some(value)), None) => value.parse::<f64>().ok().filter(|value| value.is_finite()),
        _ => None,
    }
    .ok_or_else(|| ToolError::BackendUnavailable {
        tool,
        message: "invalid released testis-specificity index".into(),
    })?;

    Ok(json!({
        "score": score,
        "library_id": "FBlc0006183",
        "reference_id": "FBrf0240104",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absence_is_distinct_from_invalid_or_duplicate_scores() {
        let format = |scores: &[Option<&str>]| format_score("get_report", scores.iter().copied());
        assert_eq!(format(&[]).unwrap(), Value::Null);
        assert_eq!(
            format(&[Some("-0.79")]).unwrap(),
            json!({"score": -0.79, "library_id": "FBlc0006183", "reference_id": "FBrf0240104"})
        );
        for scores in [&[None][..], &[Some("NaN")], &[Some("0.2"), Some("0.3")]] {
            assert!(matches!(
                format(scores),
                Err(ToolError::BackendUnavailable { .. })
            ));
        }
    }
}
