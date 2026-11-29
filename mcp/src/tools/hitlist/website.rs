use super::{
    CONVERT, FREQUENCIES, FrequencyField, MAX_CATEGORY_BYTES, MAX_CONVERTED_IDS, limit_error,
    record_id_class, unavailable,
};
use crate::{backends::website, error::ToolResult, limits::Limits};
use scraper::{Html, Selector};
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

fn parse_hitlist(tool: &'static str, doc: &Html) -> ToolResult<Vec<String>> {
    static SCRIPTS: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("script:not([src])").unwrap());
    let bad = || unavailable(tool, "website returned an unexpected HitList result");
    let mut scripts = doc
        .select(&SCRIPTS)
        .flat_map(|node| node.text())
        .flat_map(str::lines)
        .filter_map(|line| line.trim().strip_prefix("var FlyBaseHitList = "));
    let assignment = scripts
        .next()
        .and_then(|line| line.strip_suffix(';'))
        .ok_or_else(bad)?;
    let data: HitList = serde_json::from_str(assignment).map_err(|_| bad())?;
    if scripts.next().is_some() {
        return Err(bad());
    }
    Ok(data.ids)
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
    let result = parse_hitlist(CONVERT, &Html::parse_document(&body))?;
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
    let members = parse_hitlist(FREQUENCIES, &Html::parse_document(&body))?;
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
    parse_frequencies(&Html::parse_document(&body), &input, field)
}

fn frequency_heading(heading: &str) -> Option<usize> {
    let rest = heading
        .strip_prefix("Most frequent CV Terms (out of ")
        .or_else(|| heading.strip_prefix("Most frequent Field Values (out of "))?;
    rest.strip_suffix(')')?.parse().ok()
}

fn parse_frequencies(doc: &Html, input: &str, field: &FrequencyField) -> ToolResult<Frequencies> {
    static FORM: LazyLock<Selector> = LazyLock::new(|| {
        Selector::parse("form[name=refineform][action='/cgi-bin/get_analysis.pl']").unwrap()
    });
    static HEADINGS: LazyLock<Selector> = LazyLock::new(|| Selector::parse("h3").unwrap());
    static INPUTS: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("input[type=hidden][name][value]").unwrap());
    static VALUES_HEADING: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("table tr th:nth-child(2)").unwrap());
    static ROWS: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("table tr:has(td)").unwrap());
    static CATEGORY: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("a[data-refine]").unwrap());
    let bad = || {
        unavailable(
            FREQUENCIES,
            "website returned an unexpected frequency table",
        )
    };
    let mut forms = doc.select(&FORM);
    let Some(form) = forms.next() else {
        if doc
            .select(&HEADINGS)
            .any(|heading| heading.text().collect::<String>().trim() == NO_VALUES)
        {
            return Ok(Frequencies {
                total_categories: 0,
                categories: Vec::new(),
            });
        }
        return Err(bad());
    };
    if forms.next().is_some() {
        return Err(bad());
    }
    // Expression choices are sent by HitList as FBgn / FBex:<field>, which
    // the website form resolves to the FBex dataset and the field suffix.
    let (class, key) = field
        .field
        .strip_prefix("FBex:")
        .map_or((field.record_class, field.field), |key| ("FBex", key));
    for (name, value) in [
        ("db", class),
        ("mode", "RefineQuery"),
        ("convert", key),
        ("items", input),
    ] {
        let mut matches = form
            .select(&INPUTS)
            .filter(|node| node.attr("name") == Some(name));
        if matches.next().and_then(|node| node.attr("value")) != Some(value)
            || matches.next().is_some()
        {
            return Err(bad());
        }
    }
    let mut headings = form.select(&VALUES_HEADING);
    let heading = headings.next().ok_or_else(bad)?.text().collect::<String>();
    if headings.next().is_some() {
        return Err(bad());
    }
    let mut keys = BTreeSet::new();
    let mut categories = Vec::new();
    let unique_selected = input
        .split_ascii_whitespace()
        .collect::<BTreeSet<_>>()
        .len();
    for row in form.select(&ROWS) {
        let mut links = row.select(&CATEGORY);
        let link = links.next().ok_or_else(bad)?;
        let key = link.attr("data-refine").ok_or_else(bad)?;
        let count: usize = link
            .text()
            .collect::<String>()
            .trim()
            .parse()
            .map_err(|_| bad())?;
        if links.next().is_some() || !keys.insert(key) || count == 0 || count > unique_selected {
            return Err(bad());
        }
        if key.len() > MAX_CATEGORY_BYTES {
            return Err(limit_error(
                FREQUENCIES,
                "website returned a category label beyond the output limit",
            ));
        }
        categories.push(Category {
            key: key.into(),
            count,
        });
    }
    if categories.len() > VISIBLE_CATEGORY_LIMIT {
        return Err(bad());
    }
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

    fn analysis(heading: &str, rows: &str) -> Html {
        Html::parse_document(&format!(
            r#"
            <form name="refineform" method="post" action="/cgi-bin/get_analysis.pl">
              <input type="hidden" name="mode" value="RefineQuery">
              <input type="hidden" name="db" value="FBex">
              <input type="hidden" name="convert" value="STAGE">
              <input type="hidden" name="items" value="{INPUT}">
              <table><tr><th>#</th><th>{heading}</th></tr>{rows}</table>
            </form>
        "#
        ))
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
        let empty = Html::parse_document(&format!("<h3>{NO_VALUES}</h3>"));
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
        let doc = Html::parse_document(
            r#"
            <script>var example = "FBgn0000055";</script>
            <script type="text/javascript">
                var FlyBaseHitList = {"ids":["FBgn0004647"],"counts":{}};
                injectFilesFromAssetManifest("/hitlist/asset-manifest.json");
            </script>
        "#,
        );
        assert_eq!(parse_hitlist(FREQUENCIES, &doc).unwrap(), ["FBgn0004647"]);
        let empty = Html::parse_document(r#"<script>var FlyBaseHitList = {"ids":[]};</script>"#);
        assert!(parse_hitlist(FREQUENCIES, &empty).unwrap().is_empty());
        assert!(parse_hitlist(FREQUENCIES, &Html::parse_document("OK")).is_err());
    }
}
