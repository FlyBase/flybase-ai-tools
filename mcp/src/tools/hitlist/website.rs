use super::{
    CONVERT, FREQUENCIES, FrequencyField, MAX_CATEGORY_BYTES, MAX_CONVERTED_IDS, limit_error,
    record_id_class, unavailable,
};
use crate::{backends::website, error::ToolResult, limits::Limits};
use html5gum::{Error as HtmlError, StartTag, Token};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    sync::{Arc, LazyLock},
    time::Duration,
};

const CONVERSION_URL: &str = "https://flybase.org/cgi-bin/export2batch.pl";
const ANALYSIS_URL: &str = "https://flybase.org/cgi-bin/get_analysis.pl";
const UPSTREAM_BYTES: usize = 8 * 1024 * 1024;
const VISIBLE_CATEGORY_LIMIT: usize = 200;
const NO_VALUES: &str = "No values are available - there is no related data for the selected field in your set of records, or data is not available for retrieval by field.";

async fn form(
    tool: &'static str,
    url: &'static str,
    release: &str,
    fields: &[(&str, &str)],
) -> ToolResult<String> {
    let response = website::client(tool)?
        .post(url)
        .form(fields)
        .send()
        .await
        .map_err(|_| unavailable(tool, "website request failed; try again shortly"))?;
    if response.status() == reqwest::StatusCode::PAYLOAD_TOO_LARGE {
        return Err(limit_error(
            tool,
            "website response is too large; select fewer IDs",
        ));
    }
    if response.status() != reqwest::StatusCode::OK
        || !response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(';').next() == Some("text/html"))
    {
        return Err(unavailable(
            tool,
            "website did not return a HitList result; try again shortly",
        ));
    }
    let body = website::body(tool, response, UPSTREAM_BYTES).await?;
    website::check_release(tool, &body, release)?;
    Ok(body)
}

#[derive(Deserialize)]
struct HitList {
    ids: Vec<String>,
}

fn parse_hitlist(tool: &'static str, doc: &str) -> ToolResult<Vec<String>> {
    let bad = || unavailable(tool, "website returned an unexpected HitList result");
    let mut tokens = html_tokens(doc);
    let mut result = None;
    while let Some(token) = tokens.next() {
        let Token::StartTag(tag) = token else {
            continue;
        };
        if tag.name.as_slice() != b"script" || attr(&tag, b"src").is_some() {
            continue;
        }
        let script = element(&mut tokens, b"script").ok_or_else(bad)?;
        let text = element_text(&script).ok_or_else(bad)?;
        for assignment in text
            .lines()
            .filter_map(|line| line.trim().strip_prefix("var FlyBaseHitList = "))
        {
            if result.is_some() {
                return Err(bad());
            }
            let json = assignment.strip_suffix(';').ok_or_else(bad)?;
            result = Some(
                serde_json::from_str::<HitList>(json)
                    .map_err(|_| bad())?
                    .ids,
            );
        }
    }
    result.ok_or_else(bad)
}

type StockConversions = moka::future::Cache<(String, String), Arc<Vec<String>>>;
// Reuse one verified conversion for all its pages. Large gene and balancer
// selections otherwise trigger identical website work once for every page.
static STOCK_CONVERSIONS: LazyLock<StockConversions> = LazyLock::new(|| {
    StockConversions::builder()
        .max_capacity(16 * 1024 * 1024)
        .weigher(|(release, ids), result| {
            (release.len() + ids.len() + 128 + result.iter().map(|id| 24 + id.len()).sum::<usize>())
                as u32
        })
        .time_to_live(Duration::from_secs(120))
        .build()
});

pub(super) async fn convert_stocks(
    release: &str,
    ids: &BTreeSet<String>,
    limits: &Limits,
) -> ToolResult<Arc<Vec<String>>> {
    let ids = ids
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    STOCK_CONVERSIONS
        .try_get_with((release.to_owned(), ids.clone()), async {
            let _permit = limits.website(CONVERT).await?;
            fetch_stocks(release, &ids).await.map(Arc::new)
        })
        .await
        .map_err(|error| (*error).clone())
}

async fn fetch_stocks(release: &str, ids: &str) -> ToolResult<Vec<String>> {
    let body = form(
        CONVERT,
        CONVERSION_URL,
        release,
        &[
            ("mode", "convert"),
            ("caller", "hitlist"),
            ("convert", "FBst"),
            ("ids", ids),
        ],
    )
    .await?;
    let result = parse_hitlist(CONVERT, &body)?;
    if result.iter().any(|id| record_id_class(id) != Some("FBst")) {
        return Err(unavailable(
            CONVERT,
            "website returned an unexpected stock identifier",
        ));
    }
    if result.len() > MAX_CONVERTED_IDS {
        return Err(limit_error(
            CONVERT,
            "conversion returns too many distinct IDs; select fewer inputs",
        ));
    }
    Ok(result
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

async fn analysis_form(
    release: &str,
    ids: &str,
    record_class: &str,
    field: &str,
    category: Option<&str>,
) -> ToolResult<String> {
    let class = record_class.to_ascii_lowercase();
    let mode = if category.is_some() {
        "RefineQuery"
    } else {
        "FieldAnalysis"
    };
    let mut fields = vec![
        ("mode", mode),
        ("db", class.as_str()),
        ("convert", field),
        ("items", ids),
    ];
    if let Some(category) = category {
        fields.push(("refine", category));
    }
    form(FREQUENCIES, ANALYSIS_URL, release, &fields).await
}

pub(super) async fn frequency_members(
    release: &str,
    ids: &[String],
    field: &FrequencyField,
    category: &str,
) -> ToolResult<Vec<String>> {
    let input = ids.join(" ");
    let body = analysis_form(
        release,
        &input,
        field.record_class,
        field.field,
        Some(category),
    )
    .await?;
    let mut selected: BTreeSet<_> = ids.iter().map(String::as_str).collect();
    let members = parse_hitlist(FREQUENCIES, &body)?;
    if members.iter().any(|id| !selected.remove(id.as_str())) {
        return Err(unavailable(
            FREQUENCIES,
            "website refinement returned unexpected record IDs",
        ));
    }
    Ok(members)
}

pub(super) struct Category {
    pub key: String,
    pub count: usize,
}

pub(super) struct Frequencies {
    pub total_categories: usize,
    pub categories: Vec<Category>,
}

pub(super) async fn frequencies(
    release: &str,
    ids: &[String],
    field: &FrequencyField,
) -> ToolResult<Frequencies> {
    let input = ids.join(" ");
    let body = analysis_form(release, &input, field.record_class, field.field, None).await?;
    parse_frequencies(&body, &input, field)
}

fn frequency_heading(heading: &str) -> Option<usize> {
    let rest = heading
        .strip_prefix("Most frequent CV Terms (out of ")
        .or_else(|| heading.strip_prefix("Most frequent Field Values (out of "))?;
    rest.strip_suffix(')')?.parse().ok()
}

// The website emits complete, explicit elements in these responses. Use HTML5
// tokens for character references and raw-text elements, and require closure
// and nesting for each selected result element.
fn html_tokens(html: &str) -> impl Iterator<Item = Token> + '_ {
    let mut emitter = html5gum::DefaultEmitter::default();
    emitter.naively_switch_states(true);
    let mut templates = 0usize;
    html5gum::Tokenizer::new_with_emitter(html, emitter).filter_map(move |token| {
        let token = token.ok()?;
        match &token {
            Token::StartTag(tag) if tag.name.as_slice() == b"template" => {
                templates += 1;
                None
            }
            Token::EndTag(tag) if tag.name.as_slice() == b"template" => {
                templates = templates.saturating_sub(1);
                None
            }
            _ => (templates == 0).then_some(token),
        }
    })
}

fn attr<'a>(tag: &'a StartTag<()>, name: &[u8]) -> Option<&'a str> {
    std::str::from_utf8(tag.attributes.get(name)?.value.as_slice()).ok()
}

fn element(tokens: &mut impl Iterator<Item = Token>, name: &[u8]) -> Option<Vec<Token>> {
    let mut children = Vec::new();
    for token in tokens {
        match &token {
            Token::EndTag(tag) if tag.name.as_slice() == name => return Some(children),
            Token::StartTag(tag) if tag.name.as_slice() == name => return None,
            Token::Error(error) if error.value == HtmlError::DuplicateAttribute => return None,
            _ => children.push(token),
        }
    }
    None
}

fn element_text(tokens: &[Token]) -> Option<String> {
    let mut text = String::new();
    for token in tokens {
        if let Token::String(value) = token {
            text.push_str(std::str::from_utf8(value.value.as_slice()).ok()?);
        }
    }
    Some(text)
}

fn parse_frequencies(doc: &str, input: &str, field: &FrequencyField) -> ToolResult<Frequencies> {
    let bad = || {
        unavailable(
            FREQUENCIES,
            "website returned an unexpected frequency table",
        )
    };
    let mut tokens = html_tokens(doc);
    let mut form = None;
    let mut no_values = false;
    while let Some(token) = tokens.next() {
        let Token::StartTag(tag) = token else {
            continue;
        };
        match tag.name.as_slice() {
            b"form" => {
                let body = element(&mut tokens, b"form").ok_or_else(bad)?;
                if attr(&tag, b"name") == Some("refineform")
                    && attr(&tag, b"action") == Some("/cgi-bin/get_analysis.pl")
                    && form.replace(body).is_some()
                {
                    return Err(bad());
                }
            }
            b"h3" => {
                let body = element(&mut tokens, b"h3").ok_or_else(bad)?;
                no_values |= element_text(&body).ok_or_else(bad)?.trim() == NO_VALUES;
            }
            _ => {}
        }
    }
    let Some(form) = form else {
        if no_values {
            return Ok(Frequencies {
                total_categories: 0,
                categories: Vec::new(),
            });
        }
        return Err(bad());
    };

    // The website form resolves expression choices to FBex and the field suffix.
    let (class, key) = field
        .field
        .strip_prefix("FBex:")
        .map_or((field.record_class, field.field), |key| ("FBex", key));
    let mut expected = vec![
        ("db", class),
        ("mode", "RefineQuery"),
        ("convert", key),
        ("items", input),
    ];
    let mut tokens = form.into_iter();
    let mut table = None;
    while let Some(token) = tokens.next() {
        let Token::StartTag(tag) = token else {
            continue;
        };
        match tag.name.as_slice() {
            b"input" if attr(&tag, b"type") == Some("hidden") => {
                if let Some(name @ ("db" | "mode" | "convert" | "items")) = attr(&tag, b"name") {
                    let index = expected
                        .iter()
                        .position(|(key, _)| *key == name)
                        .ok_or_else(bad)?;
                    let (_, value) = expected.swap_remove(index);
                    if attr(&tag, b"value") != Some(value) {
                        return Err(bad());
                    }
                }
            }
            b"table" => {
                let body = element(&mut tokens, b"table").ok_or_else(bad)?;
                if table.replace(body).is_some() {
                    return Err(bad());
                }
            }
            _ => {}
        }
    }
    if !expected.is_empty() {
        return Err(bad());
    }

    let unique_selected = input
        .split_ascii_whitespace()
        .collect::<BTreeSet<_>>()
        .len();
    parse_frequency_table(table.ok_or_else(bad)?, unique_selected)
}

fn parse_frequency_table(table: Vec<Token>, unique_selected: usize) -> ToolResult<Frequencies> {
    let bad = || {
        unavailable(
            FREQUENCIES,
            "website returned an unexpected frequency table",
        )
    };
    let mut tokens = table.into_iter();
    let mut heading = None;
    let mut categories = Vec::new();
    let mut keys = BTreeSet::new();
    while let Some(token) = tokens.next() {
        let Token::StartTag(tag) = token else {
            continue;
        };
        if tag.name.as_slice() != b"tr" {
            continue;
        }
        let mut cells = element(&mut tokens, b"tr").ok_or_else(bad)?.into_iter();
        let mut headers = Vec::new();
        let mut category = None;
        let mut data_cells = false;
        while let Some(token) = cells.next() {
            let Token::StartTag(tag) = token else {
                continue;
            };
            match tag.name.as_slice() {
                b"th" => {
                    let body = element(&mut cells, b"th").ok_or_else(bad)?;
                    headers.push(element_text(&body).ok_or_else(bad)?);
                }
                b"td" => {
                    data_cells = true;
                    let mut cell = element(&mut cells, b"td").ok_or_else(bad)?.into_iter();
                    while let Some(token) = cell.next() {
                        let Token::StartTag(link) = token else {
                            continue;
                        };
                        if link.name.as_slice() != b"a" {
                            continue;
                        }
                        let content = element(&mut cell, b"a").ok_or_else(bad)?;
                        let Some(key) = attr(&link, b"data-refine") else {
                            continue;
                        };
                        let count: usize = element_text(&content)
                            .ok_or_else(bad)?
                            .trim()
                            .parse()
                            .map_err(|_| bad())?;
                        if category.is_some()
                            || count == 0
                            || count > unique_selected
                            || !keys.insert(key.to_owned())
                        {
                            return Err(bad());
                        }
                        if key.len() > MAX_CATEGORY_BYTES {
                            return Err(limit_error(
                                FREQUENCIES,
                                "website returned a category label beyond the output limit",
                            ));
                        }
                        category = Some(Category {
                            key: key.into(),
                            count,
                        });
                    }
                }
                _ => {}
            }
        }
        if data_cells {
            if !headers.is_empty()
                || heading.is_none()
                || categories.len() >= VISIBLE_CATEGORY_LIMIT
            {
                return Err(bad());
            }
            categories.push(category.ok_or_else(bad)?);
        } else {
            if headers.len() < 2 || heading.replace(headers.remove(1)).is_some() {
                return Err(bad());
            }
        }
    }
    let heading = heading.ok_or_else(bad)?;
    let total_categories = match heading.trim() {
        "CV Terms" | "Field Values" if !categories.is_empty() => categories.len(),
        heading => frequency_heading(heading)
            .filter(|&n| n > VISIBLE_CATEGORY_LIMIT)
            .ok_or_else(bad)?,
    };
    Ok(Frequencies {
        total_categories,
        categories,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &str = "FBgn0004647 FBgn0004647 FBgn0284084";
    const FIELD: FrequencyField = FrequencyField {
        record_class: "FBgn",
        field: "FBex:STAGE",
        label: "Expression: Developmental Stage",
    };

    fn analysis(heading: &str, rows: &str) -> String {
        format!(
            r#"
            <form name="refineform" method="post" action="/cgi-bin/get_analysis.pl">
              <input type="hidden" name="mode" value="RefineQuery">
              <input type="hidden" name="db" value="FBex">
              <input type="hidden" name="convert" value="STAGE">
              <input type="hidden" name="items" value="{INPUT}">
              <table><tr><th>#</th><th>{heading}</th></tr>{rows}</table>
            </form>
        "#
        )
    }

    #[test]
    fn parse_counts_empty_category_and_exact_drilldown_keys() {
        let doc = analysis(
            "Field Values",
            r#"
            <tr><td>1</td><td>stage &amp; tissue</td><td><a data-refine="stage &amp; tissue"><u>2</u></a></td></tr>
            <tr><td>2</td><td>empty</td><td><a data-refine="NULL">1</a></td></tr>
        "#,
        );
        let result = parse_frequencies(&doc, INPUT, &FIELD).unwrap();
        assert_eq!(result.total_categories, 2);
        assert_eq!(result.categories[0].key, "stage & tissue");
        assert_eq!(result.categories[0].count, 2);
        assert_eq!(result.categories[1].key, super::super::EMPTY_CATEGORY);
        assert!(parse_frequencies(&doc, "FBgn0004647", &FIELD).is_err());
    }

    #[test]
    fn distinguish_website_category_cap_from_no_data_or_malformed_markup() {
        for heading in ["Field Values", "CV Terms"] {
            assert!(parse_frequencies(&analysis(heading, ""), INPUT, &FIELD).is_err());
        }
        let doc = analysis("Most frequent Field Values (out of 301)", "");
        let result = parse_frequencies(&doc, INPUT, &FIELD).unwrap();
        assert_eq!(result.total_categories, 301);
        assert!(result.categories.is_empty());
        let empty = format!("<h3>{NO_VALUES}</h3>");
        assert_eq!(
            parse_frequencies(&empty, INPUT, &FIELD)
                .unwrap()
                .total_categories,
            0
        );
        let unexpected = analysis("Field Values", "<tr><td>1</td><td>incomplete</td></tr>");
        assert!(parse_frequencies(&unexpected, INPUT, &FIELD).is_err());
    }

    #[test]
    fn parse_explicit_hitlist_payload_ignores_unrelated_script() {
        let doc = r#"
            <template><script>var FlyBaseHitList = {"ids":["FBgn9999999"]};</script></template>
            <script src="example.js">var FlyBaseHitList = {"ids":["FBgn9999999"]};</script>
            <script>var example = "FBgn0000055";</script>
            <script type="text/javascript">
                var FlyBaseHitList = {"ids":["FBgn0004647"],"label":"<a data-refine='&alpha;'>ignored</a>"};
                injectFilesFromAssetManifest("/hitlist/asset-manifest.json");
            </script>
        "#;
        assert_eq!(parse_hitlist(FREQUENCIES, doc).unwrap(), ["FBgn0004647"]);
        let empty = r#"<script>var FlyBaseHitList = {"ids":[]};</script>"#;
        assert!(parse_hitlist(FREQUENCIES, empty).unwrap().is_empty());
        assert!(parse_hitlist(FREQUENCIES, "OK").is_err());
    }

    #[test]
    fn frequency_scope_preserves_decoded_keys_and_rejects_incomplete_data_rows() {
        let valid = analysis(
            "Field Values",
            r#"<tr><td><a data-refine="&alpha;&amp;&#60;">2</a></td></tr>"#,
        );
        let decoy =
            r#"<form action="/unrelated"><input type="hidden" name="items" value="wrong"></form>"#;
        let valid = format!("{decoy}{valid}");
        let result = parse_frequencies(&valid, INPUT, &FIELD).unwrap();
        assert_eq!(result.categories[0].key, "α&<");
        for malformed in [
            valid.replace("2</a>", "2"),
            valid.replace("</tr></table>", "</table>"),
            valid.replace("value=\"FBex\"", "value=\"FBex\" name=\"items\""),
        ] {
            assert!(parse_frequencies(&malformed, INPUT, &FIELD).is_err());
        }
    }
}
