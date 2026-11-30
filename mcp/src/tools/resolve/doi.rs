use super::{DataClass, ResolveParams};
use crate::{
    error::{ToolError, ToolResult},
    limits::clamp_limit,
    output::{Envelope, report_link},
    server::FlyBaseServer,
};
use rmcp::model::CallToolResult;
use serde_json::json;
use std::borrow::Cow;

fn bad_input(arg: &'static str, message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool: "resolve",
        arg,
        message: message.into(),
    }
}

pub(super) fn identifier(query: &str) -> ToolResult<Option<Cow<'_, str>>> {
    let bad = || bad_input("query", "supply a DOI such as 10.1016/0092-8674(85)90308-3");
    let mut value = Cow::Borrowed(query);
    let explicit = if query
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("doi:"))
    {
        value = Cow::Borrowed(query[4..].trim());
        true
    } else if let Some(prefix) = [
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
        "http://dx.doi.org/",
    ]
    .iter()
    .find(|prefix| {
        query
            .get(..prefix.len())
            .is_some_and(|part| part.eq_ignore_ascii_case(prefix))
    }) {
        let path = query[prefix.len()..]
            .split(['?', '#'])
            .next()
            .unwrap_or_default();
        value = Cow::Owned(crate::tools::percent_decode(path).ok_or_else(bad)?);
        true
    } else {
        false
    };
    let valid = value.split_once('/').is_some_and(|(prefix, suffix)| {
        prefix.strip_prefix("10.").is_some_and(|digits| {
            (4..=9).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
        }) && !suffix.is_empty()
            && !suffix.chars().any(|c| c.is_whitespace() || c.is_control())
    });
    if valid {
        Ok(Some(value))
    } else if explicit {
        Err(bad())
    } else {
        Ok(None)
    }
}

pub(super) async fn resolve(
    server: &FlyBaseServer,
    p: &ResolveParams,
    doi: &str,
) -> ToolResult<CallToolResult> {
    if p.species.is_some() {
        return Err(bad_input(
            "species",
            "publication DOI lookup has no species filter",
        ));
    }
    if p.data_class
        .is_some_and(|class| class != DataClass::Reference)
    {
        return Err(bad_input("data_class", "a DOI identifies a reference"));
    }
    let rows = server
        .chado
        .query("resolve", "resolve/doi", &[&doi])
        .await?;
    if rows.is_empty() {
        return Err(ToolError::NotFound {
            tool: "resolve",
            message: format!("no FlyBase reference has DOI '{doi}'"),
        });
    }
    let current = rows
        .iter()
        .filter(|row| !row.get::<_, bool>("is_obsolete"))
        .count();
    let matches: Vec<_> = rows.iter().take(clamp_limit(p.limit) as usize).map(|row| {
        let id: &str = row.get("id");
        json!({"id": id, "data_class": "reference", "matched": row.get::<_, &str>("doi"),
               "match_kind": "doi", "status": if row.get("is_obsolete") { "obsolete" } else { "current" },
               "report_url": report_link(id)})
    }).collect();
    let total = rows.len();
    let mut env = Envelope::new("resolve", &server.release)
        .summary(format!(
            "DOI '{doi}' matches {total} FlyBase reference(s), including {current} current."
        ))
        .field("total_matches", json!(total))
        .field("ambiguous", json!(ambiguous(current, total)))
        .field("matches", json!(matches));
    if current == 1 {
        env = env.link("report", report_link(rows[0].get("id")));
    }
    Ok(env.finish())
}

fn ambiguous(current: usize, total: usize) -> bool {
    current > 1 || (current == 0 && total > 1)
}

#[cfg(test)]
mod tests {
    use super::ambiguous;
    #[test]
    fn shared_doi_requires_a_unique_current_or_sole_historical_record() {
        assert!(ambiguous(2, 2));
        assert!(ambiguous(0, 2));
        assert!(!ambiguous(1, 2));
        assert!(!ambiguous(0, 1));
    }
}
