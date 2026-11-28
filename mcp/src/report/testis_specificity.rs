use super::SectionCtx;
use crate::error::{ToolError, ToolResult};
use serde_json::{Value, json};

pub(crate) async fn testis_specificity(ctx: &SectionCtx) -> ToolResult<Value> {
    let rows = ctx
        .query("report/gene/testis_specificity", &[&ctx.id])
        .await?;
    if rows.is_empty() {
        return Ok(Value::Null);
    }

    let score = match rows.as_slice() {
        [row] => row
            .get::<_, Option<&str>>("score")
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite()),
        _ => None,
    }
    .ok_or_else(|| ToolError::BackendUnavailable {
        tool: ctx.tool,
        message: "invalid released testis-specificity index".into(),
    })?;

    Ok(json!({
        "score": score,
        "library_id": "FBlc0006183",
        "reference_id": "FBrf0240104",
    }))
}
