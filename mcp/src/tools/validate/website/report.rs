use super::{Query, TOOL};
use crate::{
    backends::website::{
        self,
        markup::{attr, element, element_text, html_tokens},
    },
    error::{ToolError, ToolResult},
    output::report_link,
};
use html5gum::{StartTag, Token};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Clone, PartialEq, Eq)]
struct Match {
    id: String,
    class_label: String,
    symbol: Option<String>,
    report: Option<String>,
    repeated_mapping: bool,
    updated: bool,
}

impl Match {
    fn text_bytes(&self) -> usize {
        self.id.capacity()
            + self.class_label.capacity()
            + self.symbol.as_ref().map_or(0, String::capacity)
            + self.report.as_ref().map_or(0, String::capacity)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Matched,
    Updated,
    Ambiguous,
    Unknown,
    NotDisplayed,
}

#[derive(Serialize)]
pub(super) struct Row {
    input: String,
    status: Status,
    multiple_mappings: bool,
    matches: Vec<Match>,
}

pub(super) struct Report {
    pub(super) id: u128,
    pub(super) rows: Vec<Row>,
    pub(super) unique_validated_count: usize,
    pub(super) unknown_count: usize,
}

#[derive(PartialEq, Eq)]
struct RenderedRow {
    input: String,
    matched: Option<Match>,
    multiple: bool,
}

fn unexpected() -> ToolError {
    website::unavailable(TOOL, "unexpected or incomplete FlyBase ID Validator report")
}

impl Report {
    pub(super) fn parse(doc: &str, query: &Query) -> ToolResult<Self> {
        website::check_release(TOOL, doc, &query.release)?;
        if !doc.trim_end().ends_with("</html>") {
            return Err(unexpected());
        }
        let mut tokens = html_tokens(doc);
        let mut counts = None;
        let mut table = None;
        let mut footer = false;
        let mut release_found = false;
        let mut footer_closed = false;
        let mut body_closed = false;
        let mut html_closed = false;
        while let Some(token) = tokens.next() {
            match token {
                Token::String(text) => {
                    let text =
                        std::str::from_utf8(text.value.as_slice()).map_err(|_| unexpected())?;
                    if text.trim_start().starts_with("Submitted Items:") {
                        if counts.is_some() || table.is_some() {
                            return Err(unexpected());
                        }
                        counts = Some(read_counts(text).ok_or_else(unexpected)?);
                    }
                }
                Token::StartTag(tag) if tag.name.as_slice() == b"footer" => footer = true,
                Token::EndTag(tag) if tag.name.as_slice() == b"footer" => {
                    if !footer || !release_found || footer_closed {
                        return Err(unexpected());
                    }
                    footer = false;
                    footer_closed = true;
                }
                Token::EndTag(tag) if tag.name.as_slice() == b"body" => {
                    if !footer_closed || body_closed {
                        return Err(unexpected());
                    }
                    body_closed = true;
                }
                Token::EndTag(tag) if tag.name.as_slice() == b"html" => {
                    if !body_closed || html_closed {
                        return Err(unexpected());
                    }
                    html_closed = true;
                }
                Token::StartTag(tag)
                    if tag.name.as_slice() == b"strong" && attr(&tag, b"id") == Some("release") =>
                {
                    let text = element(&mut tokens, b"strong")
                        .and_then(|body| element_text(&body))
                        .ok_or_else(unexpected)?;
                    let verified = text
                        .strip_prefix("version ")
                        .and_then(|s| s.split_once(','));
                    if !footer
                        || table.is_none()
                        || release_found
                        || !verified.is_some_and(|(release, _)| release == query.release)
                    {
                        return Err(unexpected());
                    }
                    release_found = true;
                }
                Token::StartTag(tag) if tag.name.as_slice() == b"table" => {
                    let body = element(&mut tokens, b"table").ok_or_else(unexpected)?;
                    if let Some(rows) = read_table(body)?
                        && (counts.is_none() || table.replace(rows).is_some())
                    {
                        return Err(unexpected());
                    }
                }
                _ => {}
            }
        }
        let (submitted, unique_validated_count, unknown_count) = counts.ok_or_else(unexpected)?;
        if !html_closed || submitted != query.ids.len() {
            return Err(unexpected());
        }
        let rows = bind_rows(
            &table.ok_or_else(unexpected)?,
            query,
            unique_validated_count,
            unknown_count,
        )?;
        Ok(Self {
            id: rand::random(),
            rows,
            unique_validated_count,
            unknown_count,
        })
    }

    pub(super) fn byte_weight(&self) -> usize {
        self.rows.capacity() * size_of::<Row>()
            + self
                .rows
                .iter()
                .map(|row| {
                    row.input.capacity()
                        + row.matches.capacity() * size_of::<Match>()
                        + row.matches.iter().map(Match::text_bytes).sum::<usize>()
                })
                .sum::<usize>()
    }
}

fn read_counts(text: &str) -> Option<(usize, usize, usize)> {
    let (submitted, rest) = text
        .trim()
        .strip_prefix("Submitted Items:")?
        .split_once('|')?;
    let (unique, unknown) = rest
        .trim_start()
        .strip_prefix("Unique Validated/Updated IDs:")?
        .split_once('|')?;
    let unknown = unknown.trim_start().strip_prefix("Unknown IDs:")?;
    Some((
        submitted.trim().parse().ok()?,
        unique.trim().parse().ok()?,
        unknown.trim().parse().ok()?,
    ))
}

fn read_table(body: Vec<Token>) -> ToolResult<Option<Vec<RenderedRow>>> {
    let mut tokens = body.into_iter();
    let mut headers = 0;
    let mut rendered = Vec::new();
    while let Some(token) = tokens.next() {
        let Token::StartTag(tag) = token else {
            continue;
        };
        if tag.name.as_slice() != b"tr" {
            continue;
        }
        let contents = element(&mut tokens, b"tr").ok_or_else(unexpected)?;
        if headers == 0 {
            if element_text(&contents).is_some_and(|text| text.trim() == "Validation report")
                && contents.iter().any(|token| matches!(token, Token::StartTag(th) if th.name.as_slice() == b"th" && attr(th, b"colspan") == Some("5")))
            {
                headers = 1;
            }
        } else if headers == 1 {
            let labels = element_text(&contents).ok_or_else(unexpected)?;
            if ![
                "Export",
                "Submitted Item",
                "Validated ID",
                "Data Class",
                "Related record",
            ]
            .iter()
            .all(|label| labels.contains(label))
            {
                return Err(unexpected());
            }
            headers = 2;
        } else {
            rendered.push(read_row(contents)?);
        }
    }
    match headers {
        0 => Ok(None),
        2 => Ok(Some(rendered)),
        _ => Err(unexpected()),
    }
}

type Cell = (StartTag<()>, Vec<Token>);

fn read_row(contents: Vec<Token>) -> ToolResult<RenderedRow> {
    let mut cells: Vec<Cell> = Vec::new();
    let mut tokens = contents.into_iter();
    while let Some(token) = tokens.next() {
        match token {
            Token::String(text)
                if std::str::from_utf8(text.value.as_slice())
                    .is_ok_and(|s| s.trim().is_empty()) => {}
            Token::StartTag(td) if td.name.as_slice() == b"td" => {
                let content = element(&mut tokens, b"td").ok_or_else(unexpected)?;
                cells.push((td, content));
            }
            _ => return Err(unexpected()),
        }
    }
    if let [(tag, content)] = cells.as_slice() {
        let text = element_text(content).ok_or_else(unexpected)?;
        let input = text
            .trim()
            .strip_suffix(" - unknown ID")
            .ok_or_else(unexpected)?;
        if attr(tag, b"colspan") != Some("5")
            || input.is_empty()
            || content.iter().any(|t| !matches!(t, Token::String(_)))
        {
            return Err(unexpected());
        }
        return Ok(RenderedRow {
            input: input.into(),
            matched: None,
            multiple: false,
        });
    }
    let [check, submitted, current, class, related] = cells.as_slice() else {
        return Err(unexpected());
    };
    let [Token::StartTag(checkbox)] = check.1.as_slice() else {
        return Err(unexpected());
    };
    if checkbox.name.as_slice() != b"input"
        || attr(checkbox, b"class") != Some("validated")
        || attr(checkbox, b"type") != Some("checkbox")
        || attr(checkbox, b"name") != Some("items")
        || attr(checkbox, b"checked") != Some("checked")
    {
        return Err(unexpected());
    }
    let (input, multiple) = decorated_text(&submitted.1)?;
    let (id, repeated_mapping) = decorated_text(&current.1)?;
    if attr(checkbox, b"value") != Some(id.as_str()) || !valid_id(&id) {
        return Err(unexpected());
    }
    let updated = match attr(&submitted.0, b"style") {
        Some("background-color:#ffffbb;") if input != id => true,
        Some("background-color:#ccFFcc;" | "background-color:#ccffcc;") => false,
        _ => return Err(unexpected()),
    };
    let class_label = element_text(&class.1)
        .ok_or_else(unexpected)?
        .trim()
        .to_owned();
    if class_label.is_empty() || class.1.iter().any(|t| !matches!(t, Token::String(_))) {
        return Err(unexpected());
    }
    let (symbol, report) = related_record(&related.1, &id)?;
    Ok(RenderedRow {
        input,
        matched: Some(Match {
            id,
            class_label,
            symbol,
            report,
            repeated_mapping,
            updated,
        }),
        multiple,
    })
}

fn decorated_text(cell: &[Token]) -> ToolResult<(String, bool)> {
    let mut text = String::new();
    let mut warning = false;
    let mut tokens = cell.iter().cloned();
    while let Some(token) = tokens.next() {
        match token {
            Token::String(s) => {
                text.push_str(std::str::from_utf8(s.value.as_slice()).map_err(|_| unexpected())?)
            }
            Token::StartTag(tag)
                if tag.name.as_slice() == b"span"
                    && attr(&tag, b"style") == Some("background-color:#ffffbb")
                    && !warning =>
            {
                let children = element(&mut tokens, b"span").ok_or_else(unexpected)?;
                if !element_text(&children).is_some_and(|marker| marker.trim() == "!") {
                    return Err(unexpected());
                }
                warning = true;
            }
            _ => return Err(unexpected()),
        }
    }
    Ok((text.trim().to_owned(), warning))
}

fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (11..=14).contains(&bytes.len())
        && bytes.starts_with(b"FB")
        && bytes[2..4].iter().all(u8::is_ascii_lowercase)
        && bytes[4..].iter().all(u8::is_ascii_digit)
}

fn related_record(cell: &[Token], id: &str) -> ToolResult<(Option<String>, Option<String>)> {
    let mut tokens = cell.iter().cloned();
    let mut related = None;
    let mut unlinked = false;
    while let Some(token) = tokens.next() {
        match token {
            Token::String(text) => match std::str::from_utf8(text.value.as_slice())
                .map_err(|_| unexpected())?
                .trim()
            {
                "" => {}
                "unknown" if !unlinked => unlinked = true,
                _ => return Err(unexpected()),
            },
            Token::StartTag(tag) if tag.name.as_slice() == b"a" && related.is_none() => {
                if attr(&tag, b"href") != Some(format!("/reports/{id}").as_str()) {
                    return Err(unexpected());
                }
                let symbol = element(&mut tokens, b"a")
                    .and_then(|inner| element_text(&inner))
                    .ok_or_else(unexpected)?;
                if symbol.trim().is_empty() {
                    return Err(unexpected());
                }
                related = Some(symbol);
            }
            _ => return Err(unexpected()),
        }
    }
    match (related, unlinked) {
        (Some(symbol), false) => Ok((Some(symbol), Some(report_link(id)))),
        (None, true) => Ok((None, None)),
        _ => Err(unexpected()),
    }
}

fn bind_rows(
    rendered: &[RenderedRow],
    query: &Query,
    expected_unique: usize,
    expected_unknown: usize,
) -> ToolResult<Vec<Row>> {
    let mut displayed: HashMap<&str, usize> = HashMap::new();
    let mut submitted: HashMap<&str, usize> = HashMap::new();
    let mut unique_ids = HashSet::new();
    let mut unknown_inputs = HashSet::new();
    for input in &query.ids {
        *submitted.entry(input).or_default() += 1;
    }
    for row in rendered {
        if !submitted.contains_key(row.input.as_str()) {
            return Err(unexpected());
        }
        *displayed.entry(&row.input).or_default() += 1;
        if let Some(matched) = &row.matched {
            unique_ids.insert(matched.id.as_str());
        } else {
            unknown_inputs.insert(row.input.as_str());
        }
    }
    if unique_ids.len() != expected_unique || unknown_inputs.len() != expected_unknown {
        return Err(unexpected());
    }
    let mut remaining = rendered;
    let mut previous: HashMap<&str, &[RenderedRow]> = HashMap::new();
    let mut rows = Vec::with_capacity(query.ids.len());
    for input in &query.ids {
        let matches = displayed.get(input.as_str()).copied().unwrap_or(0);
        let occurrences = submitted[input.as_str()];
        // Every occurrence of a given input renders the same ordered rows. Dividing by
        // its occurrence count recovers the boundary even for adjacent repeated inputs.
        if matches % occurrences != 0 || (matches == 0 && query.non_dmel) {
            return Err(unexpected());
        }
        let (group, rest) = remaining
            .split_at_checked(matches / occurrences)
            .ok_or_else(unexpected)?;
        remaining = rest;
        if group.iter().any(|r| r.input != *input)
            || previous
                .insert(input, group)
                .is_some_and(|prior| prior != group)
        {
            return Err(unexpected());
        }
        let first = group.first();
        let multiple_mappings = first.is_some_and(|r| r.multiple);
        let status = match first {
            None => Status::NotDisplayed,
            Some(first) if first.matched.is_none() && group.len() == 1 => Status::Unknown,
            Some(first) => {
                let mut distinct = HashSet::new();
                for row in group {
                    if row.multiple != first.multiple
                        || !row
                            .matched
                            .as_ref()
                            .is_some_and(|m| distinct.insert(m.id.as_str()))
                    {
                        return Err(unexpected());
                    }
                }
                if group.len() > 1 {
                    if !multiple_mappings {
                        return Err(unexpected());
                    }
                    Status::Ambiguous
                } else if first.matched.as_ref().is_some_and(|m| m.updated) {
                    Status::Updated
                } else {
                    Status::Matched
                }
            }
        };
        rows.push(Row {
            input: input.clone(),
            status,
            multiple_mappings,
            matches: group.iter().filter_map(|r| r.matched.clone()).collect(),
        });
    }
    if !remaining.is_empty() {
        return Err(unexpected());
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TABLE: &str = "<table><tr><th colspan='5'>Validation report</th></tr><tr><th>Export</th><th>Submitted Item</th><th>Validated ID</th><th>Data Class</th><th>Related record</th></tr>";
    const FOOTER: &str = r#"<footer><strong id="release">version FB2026_03, released September 17, 2026</strong></footer>"#;
    const MARKER: &str = r#"<span style="background-color:#ffffbb"><b> ! </b></span>"#;

    fn query(ids: &[&str], non_dmel: bool) -> Query {
        Query {
            release: "FB2026_03".to_owned(),
            ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            synonyms: true,
            non_dmel,
        }
    }

    fn page(rows: &str, counts: (usize, usize, usize)) -> String {
        let (submitted, unique, unknown) = counts;
        format!(
            "<html><body><span>Submitted Items: {submitted} &nbsp;|&nbsp; Unique Validated/Updated IDs: {unique} &nbsp;|&nbsp; Unknown IDs: {unknown}</span>{TABLE}{rows}</table>{FOOTER}</body></html>"
        )
    }

    fn matched(input: &str, id: &str, updated: bool, multi: bool, repeated: bool) -> String {
        let color = if updated { "ffffbb" } else { "ccFFcc" };
        let input_warning = if multi { MARKER } else { "" };
        let output_warning = if repeated { MARKER } else { "" };
        format!(
            "<tr> <td><input type='checkbox' class='validated' name='items' value='{id}' checked='checked'></td><td style='background-color:#{color};'>&nbsp;{input}&nbsp;{input_warning}</td> <td>{id}{output_warning}</td> <td> Gene </td><td>&nbsp;<a href='/reports/{id}'>α-Spec[1]</a>&nbsp;</td></tr>"
        )
    }

    fn unknown(input: &str) -> String {
        format!("<tr><td colspan='5'>&nbsp;{input} - unknown ID&nbsp;</td></tr>")
    }

    #[test]
    fn binds_statuses_alternatives_and_repeated_occurrences_in_native_order() {
        let ambiguous = matched("wg", "FBgn0284084", false, true, true)
            + &matched("wg", "FBtp0001652", false, true, true);
        let rows = format!(
            "{ambiguous}{ambiguous}{}{}{}",
            matched("CG10480", "FBgn0002638", true, false, false),
            unknown("&lt;x&gt;"),
            matched("Dmel\\Adh", "FBgn0000055", false, false, false)
        );
        let report = Report::parse(
            &page(&rows, (6, 4, 1)),
            &query(
                &["wg", "Dsim\\Adh", "wg", "CG10480", "<x>", "Dmel\\Adh"],
                false,
            ),
        )
        .unwrap();
        let data = json!(report.rows);
        assert_eq!(
            (report.unique_validated_count, report.unknown_count),
            (4, 1)
        );
        assert_eq!(
            data.as_array()
                .unwrap()
                .iter()
                .map(|r| r["status"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "ambiguous",
                "not_displayed",
                "ambiguous",
                "updated",
                "unknown",
                "matched"
            ]
        );
        assert_eq!(data[0], data[2]);
        assert_eq!(data[0]["matches"][0]["id"], "FBgn0284084");
        assert_eq!(data[0]["matches"][1]["id"], "FBtp0001652");
        assert_eq!(data[0]["matches"][0]["repeated_mapping"], true);
        assert_eq!(data[0]["multiple_mappings"], true);
        assert_eq!(data[3]["matches"][0]["updated"], true);
        assert_eq!(data[4]["input"], "<x>");
        assert_eq!(data[5]["matches"][0]["symbol"], "α-Spec[1]");
    }

    #[test]
    fn explicit_unknown_and_omitted_rows_use_distinct_source_counts() {
        let absent = unknown("missing");
        let doc = page(&format!("{absent}{absent}"), (3, 0, 1));
        let report =
            Report::parse(&doc, &query(&["missing", "Dsim\\Adh", "missing"], false)).unwrap();
        let data = json!(report.rows);
        assert_eq!(data[0]["status"], "unknown");
        assert_eq!(data[1]["status"], "not_displayed");
        assert_eq!(data[2], data[0]);
        assert!(Report::parse(&doc, &query(&["missing", "Dsim\\Adh", "missing"], true)).is_err());
        let none = Report::parse(&page("", (1, 0, 0)), &query(&["Dsim\\Adh"], false)).unwrap();
        assert_eq!(json!(none.rows)[0]["status"], "not_displayed");
    }

    #[test]
    fn rejects_missing_or_contradictory_results_and_unrelated_links() {
        let a = matched("wg", "FBgn0284084", false, true, true);
        let b = matched("wg", "FBtp0001652", false, true, true);
        let base = format!("{a}{b}{a}{b}");
        let good = page(&base, (2, 2, 0));
        let q = query(&["wg", "wg"], false);
        assert!(Report::parse(&good, &q).is_ok());
        for bad in [
            good.replace("FB2026_03", "FB2026_02"),
            good.replace(FOOTER, &format!("<!--{FOOTER}-->")),
            good.replace(FOOTER, &format!("<template>{FOOTER}</template>")),
            good.trim_end_matches("</html>").into(),
            good.replace("</footer>", ""),
            good.replace("</body>", ""),
            good.replacen("</table>", "", 1),
            good.replacen("<td> Gene </td>", "<td> Gene </td><td> unexpected </td>", 1),
            good.replacen("/reports/FBgn0284084", "/reports/FBgn0000001", 1),
            good.replacen("value='FBgn0284084'", "value='FBgn0000001'", 1),
            good.replacen("Unknown IDs: 0", "Unknown IDs: 1", 1),
            page(&format!("{a}{b}{a}"), (2, 2, 0)),
            page(&format!("{a}{a}{b}{b}"), (2, 2, 0)),
            page(&base, (1, 2, 0)),
            page(&base, (2, 3, 0)),
        ] {
            assert!(
                Report::parse(&bad, &q).is_err(),
                "unexpectedly accepted {bad}"
            );
        }
    }
}
