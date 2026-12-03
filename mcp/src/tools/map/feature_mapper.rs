//! Read the release-stamped GFF rows printed by FlyBase FeatureMapper.
use super::{MAX_COORD, MapParams};
use crate::{
    backends::website,
    error::{ToolError, ToolResult},
    limits::Limits,
    output::Envelope,
    server::FlyBaseServer,
    tools::sequence::{MAX_REGION, Region},
};
use html5gum::{DefaultEmitter, StartTag, Token, Tokenizer};
use rmcp::model::CallToolResult;
use serde::Serialize;
use serde_json::json;
use std::collections::HashSet;

const TOOL: &str = "map_features";
const URL: &str = "https://flybase.org/cgi-bin/ftmapper.pl";
const MAX_HTML_BYTES: usize = 1024 * 1024;
const MAX_INPUTS: usize = 8;
const CHOICES: &str = include_str!("../../../data/feature_mapper_types.tsv");

fn choices() -> impl Iterator<Item = (&'static str, &'static str)> {
    CHOICES.lines().filter_map(|line| line.split_once('\t'))
}

fn invalid(arg: &'static str, message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool: TOOL,
        arg,
        message: message.into(),
    }
}

fn exact_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    matches!(bytes.len(), 11 | 14)
        && bytes.starts_with(b"FB")
        && bytes[2..4].iter().all(u8::is_ascii_lowercase)
        && bytes[4..].iter().all(u8::is_ascii_digit)
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Matched,
    NoMatchingFeatures,
    LandmarkUnmapped,
}

#[derive(Serialize)]
struct Landmark<'a> {
    id: &'a str,
    status: Status,
    first_gff_row: usize,
    gff_rows: usize,
}

struct Mapping<'a> {
    landmarks: Vec<Landmark<'a>>,
    gff: String,
    gff_rows: usize,
}

fn void_element(name: &[u8]) -> bool {
    matches!(
        name,
        b"area"
            | b"base"
            | b"br"
            | b"col"
            | b"embed"
            | b"hr"
            | b"img"
            | b"input"
            | b"link"
            | b"meta"
            | b"param"
            | b"source"
            | b"track"
            | b"wbr"
    )
}

fn visible_tokens(html: &str) -> impl Iterator<Item = Token> + '_ {
    let mut emitter = DefaultEmitter::default();
    emitter.naively_switch_states(true);
    let mut inert: Option<(Vec<u8>, usize)> = None;
    let mut templates = 0usize;
    Tokenizer::new_with_emitter(html, emitter).filter_map(move |token| {
        let token = token.ok()?;
        // End tags inside a template cannot close an outer hidden element.
        if start_name(&token, b"template") {
            let boundary = templates == 0 && inert.is_none();
            templates += 1;
            return boundary.then_some(token);
        }
        if templates > 0 {
            if end(&token, b"template") {
                templates -= 1;
                if templates == 0 && inert.is_none() {
                    return Some(token);
                }
            }
            return None;
        }
        if let Some((name, depth)) = &mut inert {
            if start_name(&token, name) {
                *depth += 1;
            } else if end(&token, name) {
                *depth -= 1;
                if *depth == 0 {
                    inert = None;
                    return Some(token);
                }
            }
            return None;
        }
        if let Token::StartTag(tag) = &token {
            let name = tag.name.as_slice();
            if attribute(tag, b"hidden").is_some() && !void_element(name) {
                // Preserve the delimiters so hidden rows fail closed inside results.
                inert = Some((name.to_vec(), 1));
            }
        }
        Some(token)
    })
}

fn start_name(token: &Token, name: &[u8]) -> bool {
    matches!(token, Token::StartTag(tag) if tag.name.as_slice() == name)
}

fn start(token: &Token, name: &[u8]) -> bool {
    matches!(token, Token::StartTag(tag) if !tag.self_closing && tag.name.as_slice() == name
        && attribute(tag, b"hidden").is_none())
}

fn end(token: &Token, name: &[u8]) -> bool {
    matches!(token, Token::EndTag(tag) if tag.name.as_slice() == name)
}

fn attribute<'a>(tag: &'a StartTag<()>, name: &[u8]) -> Option<&'a [u8]> {
    Some(tag.attributes.get(name)?.value.as_slice())
}

fn content(tokens: &mut impl Iterator<Item = Token>) -> Option<Token> {
    tokens.find(|token| {
        !matches!(token, Token::String(text) if text.value.as_slice().iter().all(u8::is_ascii_whitespace))
    })
}

fn text(tokens: &mut impl Iterator<Item = Token>, tag_name: &[u8]) -> Option<String> {
    let mut result = String::new();
    for token in tokens {
        match token {
            Token::String(value) => result.push_str(std::str::from_utf8(&value.value).ok()?),
            token if end(&token, tag_name) => return Some(result),
            _ => return None,
        }
    }
    None
}

fn heading(tokens: &mut impl Iterator<Item = Token>, id: &str) -> Option<()> {
    if !start(&content(tokens)?, b"tr")
        || !start(&content(tokens)?, b"td")
        || !start(&content(tokens)?, b"h4")
    {
        return None;
    }
    let Token::String(value) = tokens.next()? else {
        return None;
    };
    let mut token = content(tokens)?;
    // The native landmark heading ends with an empty paragraph start tag.
    if start(&token, b"p") {
        token = content(tokens)?;
    }
    (value.value.as_slice() == id.as_bytes()
        && end(&token, b"h4")
        && end(&content(tokens)?, b"td")
        && end(&content(tokens)?, b"tr"))
    .then_some(())
}

fn unmapped(tokens: &mut impl Iterator<Item = Token>) -> Option<()> {
    let Token::String(note) = tokens.next()? else {
        return None;
    };
    let Token::StartTag(link) = content(tokens)? else {
        return None;
    };
    (note.value.as_slice()
        == b"No matches found. Note that symbol/ID searches are case sensitive, see "
        && link.name.as_slice() == b"a"
        && attribute(&link, b"href") == Some(b"/wiki/FlyBase:Feature_Mapper")
        && text(tokens, b"a")?.trim() == "Feature Mapper Help"
        && text(tokens, b"p")?.trim() == "for more details.")
        .then_some(())
}

fn position(value: &str) -> Option<u64> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number = value.parse().ok()?;
    (number > 0).then_some(number)
}

fn gff_row(tokens: &mut impl Iterator<Item = Token>) -> Option<String> {
    if !start(&content(tokens)?, b"td") {
        return None;
    }
    let row = text(tokens, b"td")?;
    if !end(&content(tokens)?, b"tr") || row.contains(['\n', '\r', '\0']) {
        return None;
    }
    let mut fields = row.split('\t');
    let start = position(fields.nth(3)?)?;
    let stop = position(fields.next()?)?;
    (start <= stop && fields.count() == 4).then_some(row)
}

fn read_landmarks<'a>(
    tokens: &mut impl Iterator<Item = Token>,
    ids: &'a [&str],
) -> Option<Mapping<'a>> {
    let mut mapping = Mapping {
        landmarks: Vec::with_capacity(ids.len()),
        gff: String::new(),
        gff_rows: 0,
    };
    for &id in ids {
        if !start(&content(tokens)?, b"table") {
            return None;
        }
        heading(tokens, id)?;
        let first_gff_row = mapping.gff_rows;
        let mut token = content(tokens)?;
        while start(&token, b"tr") {
            mapping.gff.push_str(&gff_row(tokens)?);
            mapping.gff.push('\n');
            mapping.gff_rows += 1;
            token = content(tokens)?;
        }
        let gff_rows = mapping.gff_rows - first_gff_row;
        let status = if gff_rows == 0 && start(&token, b"p") {
            unmapped(tokens)?;
            token = content(tokens)?;
            Status::LandmarkUnmapped
        } else if gff_rows == 0 {
            Status::NoMatchingFeatures
        } else {
            Status::Matched
        };
        if !end(&token, b"table") {
            return None;
        }
        mapping.landmarks.push(Landmark {
            id,
            status,
            first_gff_row,
            gff_rows,
        });
    }
    end(&content(tokens)?, b"pre").then_some(mapping)
}

fn download_control(token: &Token) -> bool {
    matches!(token, Token::StartTag(tag) if tag.name.as_slice() == b"input"
        && attribute(tag, b"hidden").is_none()
        && attribute(tag, b"value") == Some(b"Get ALL-in-one GFF file"))
}

fn release_marker(token: &Token) -> bool {
    matches!(token, Token::StartTag(tag) if attribute(tag, b"id") == Some(b"release"))
}

fn check_footer(tokens: &mut impl Iterator<Item = Token>, release: &str) -> Option<()> {
    let mut in_footer = false;
    let mut closed = false;
    let mut matched = false;
    while let Some(token) = tokens.next() {
        if download_control(&token)
            || start_name(&token, b"pre")
            || (in_footer
                && (start_name(&token, b"template")
                    || matches!(&token, Token::StartTag(tag) if attribute(tag, b"hidden").is_some())))
        {
            return None;
        }
        if start(&token, b"footer") {
            if in_footer || closed {
                return None;
            }
            in_footer = true;
        } else if end(&token, b"footer") {
            if !in_footer {
                return None;
            }
            in_footer = false;
            closed = true;
        } else if release_marker(&token) {
            if !in_footer || matched || !start(&token, b"strong") {
                return None;
            }
            let label = text(tokens, b"strong")?;
            let (version, date) = label
                .trim()
                .strip_prefix("version ")?
                .split_once(", released ")?;
            if version != release || date.is_empty() {
                return None;
            }
            matched = true;
        }
    }
    (matched && closed).then_some(())
}

fn parse<'a>(html: &str, ids: &'a [&str], release: &str) -> Option<Mapping<'a>> {
    let mut tokens = visible_tokens(html);
    let mut expected = false;
    while let Some(token) = tokens.next() {
        if release_marker(&token) || start(&token, b"footer") {
            return None;
        }
        if download_control(&token) {
            if expected {
                return None;
            }
            expected = true;
        } else if expected && start_name(&token, b"pre") {
            if !start(&token, b"pre") {
                return None;
            }
            let mapping = read_landmarks(&mut tokens, ids)?;
            check_footer(&mut tokens, release)?;
            return Some(mapping);
        }
    }
    None
}

const REGION_ARMS: [&str; 6] = ["2L", "2R", "3L", "3R", "4", "X"];

fn region_landmark(region: &Region) -> ToolResult<String> {
    if !REGION_ARMS.contains(&region.chromosome.as_str()) {
        return Err(invalid(
            "region.chromosome",
            "FeatureMapper coordinate input accepts 2L, 2R, 3L, 3R, 4 or X",
        ));
    }
    if region.strand.is_some()
        || region.start == 0
        || region.start > region.end
        || region.end > MAX_COORD
    {
        return Err(invalid(
            "region",
            "provide a 1-based inclusive interval without a strand selector",
        ));
    }
    if region.end - region.start + 1 > MAX_REGION {
        return Err(ToolError::LimitExceeded {
            tool: TOOL,
            message: format!("FeatureMapper interval exceeds {MAX_REGION} bases"),
        });
    }
    Ok(format!(
        "{}:{}..{}",
        region.chromosome, region.start, region.end
    ))
}

pub(super) async fn run(server: &FlyBaseServer, params: MapParams) -> ToolResult<CallToolResult> {
    run_at(&server.limits, &server.release, params, URL).await
}

async fn run_at(
    limits: &Limits,
    release: &str,
    params: MapParams,
    url: &str,
) -> ToolResult<CallToolResult> {
    if params.id.is_some()
        || params.feature_types.is_some()
        || params.padding.is_some()
        || params.limit.is_some()
        || params.offset.is_some()
        || params
            .species
            .as_deref()
            .is_some_and(|species| species != "Dmel")
    {
        return Err(invalid(
            "source",
            "FeatureMapper uses ids or region with optional feature_mapper_types and include_overlaps for Dmel",
        ));
    }
    let envelope = Envelope::new(TOOL, release).field("source", json!("feature_mapper"));
    if params.list_options.unwrap_or(false) {
        if params.ids.is_some()
            || params.region.is_some()
            || params.feature_mapper_types.is_some()
            || params.include_overlaps.is_some()
        {
            return Err(invalid("list_options", "use without mapping inputs"));
        }
        return Ok(envelope
            .summary("Available FlyBase FeatureMapper feature types and coordinate arms.")
            .field("region_chromosomes", json!(REGION_ARMS))
            .field(
                "feature_mapper_types",
                json!(choices().map(|(name, _)| name).collect::<Vec<_>>()),
            )
            .finish());
    }
    let coordinate;
    let ids = match (params.ids.as_deref(), params.region.as_ref()) {
        (Some(requested), None) => {
            if !(1..=MAX_INPUTS).contains(&requested.len())
                || requested.iter().any(|id| !exact_id(id))
            {
                return Err(invalid("ids", "submit 1 to 8 exact FlyBase record IDs"));
            }
            let mut seen = HashSet::new();
            requested
                .iter()
                .map(String::as_str)
                .filter(|id| seen.insert(*id))
                .collect()
        }
        (None, Some(region)) => {
            coordinate = region_landmark(region)?;
            vec![coordinate.as_str()]
        }
        _ => {
            return Err(invalid(
                "source",
                "provide either selected ids or one region for FeatureMapper",
            ));
        }
    };
    let mut selectors = Vec::new();
    if let Some(types) = &params.feature_mapper_types {
        if types.is_empty() || types.len() > choices().count() {
            return Err(invalid(
                "feature_mapper_types",
                "choose names from list_options",
            ));
        }
        for name in types {
            let (_, selector) = choices()
                .find(|(label, _)| *label == name)
                .ok_or_else(|| invalid("feature_mapper_types", "choose names from list_options"))?;
            selectors.push(selector);
        }
    }
    let landmarks = ids.join("\n");
    let mut form = vec![
        ("xfield1", landmarks.as_str()),
        ("interval", "within"),
        ("species", "dmel"),
        ("mode", "gff"),
    ];
    if params.include_overlaps.unwrap_or(true) {
        form.push(("overlap", "yes"));
    }
    form.extend(selectors.into_iter().map(|selector| ("objtype", selector)));
    let _permit = limits.website(TOOL).await?;
    let response = website::client(TOOL)?
        .post(url)
        .form(&form)
        .send()
        .await
        .map_err(|_| website::unavailable(TOOL, "could not query FlyBase FeatureMapper"))?;
    website::check_content_type(TOOL, &response, "text/html")?;
    let html = website::body(TOOL, response, MAX_HTML_BYTES).await?;
    let mapping = parse(&html, &ids, release).ok_or_else(|| {
        website::unavailable(
            TOOL,
            "could not verify the FlyBase FeatureMapper release or result",
        )
    })?;
    envelope
        .summary(format!("{} FeatureMapper GFF rows.", mapping.gff_rows))
        .link("feature_mapper", "https://flybase.org/featuremapper".into())
        .field("filename", json!("feature-mapper.gff"))
        .field("gff_rows", json!(mapping.gff_rows))
        .field("landmarks", json!(mapping.landmarks))
        .field("gff", json!(mapping.gff))
        .finish_with_truncation(|_| {
            Err(ToolError::LimitExceeded {
                tool: TOOL,
                message: "FeatureMapper GFF exceeds the response limit; choose a smaller interval, fewer landmarks, or fewer feature types".into(),
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = concat!(
        "<script>const ignored = '<input value=\"Get ALL-in-one GFF file\"><pre>';</script>",
        "<input value=\"Get ALL-in-one GFF file\"><pre>",
        "<table><tr><td><h4>FBgn0004647<p></h4></td></tr>",
        "<tr><td>X\t.\tgene\t2\t7\t.\t+\t.\tName=A &amp; B &lt; C</td></tr></table>",
        "<table><tr><td><h4>FBsf0000428056<p></h4></td></tr></table>",
        "<table><tr><td><h4>FBgn9999999<p></h4></td></tr>",
        "<p>No matches found. Note that symbol/ID searches are case sensitive, see ",
        "<a href=\"/wiki/FlyBase:Feature_Mapper\">Feature Mapper Help </a> for more details.</p>",
        "</table></pre><footer><strong id=\"release\">version FB2026_03, released September 17, 2026</strong></footer>"
    );
    const RELEASE: &str = "FB2026_03";
    const IDS: &[&str] = &["FBgn0004647", "FBsf0000428056", "FBgn9999999"];

    #[test]
    fn coordinate_inputs_follow_native_grammar_and_service_bounds() {
        let mut region = Region {
            chromosome: "X".into(),
            start: 1,
            end: MAX_REGION,
            strand: None,
        };
        assert_eq!(
            region_landmark(&region).unwrap(),
            format!("X:1..{MAX_REGION}")
        );
        region.end += 1;
        assert!(region_landmark(&region).is_err());
        region.end = 1;
        assert_eq!(region_landmark(&region).unwrap(), "X:1..1");
        region.strand = Some(-1);
        assert!(region_landmark(&region).is_err());
        region.strand = None;
        region.start = MAX_COORD;
        region.end = MAX_COORD;
        assert!(region_landmark(&region).is_ok());
        for (start, end) in [(0, 1), (2, 1), (MAX_COORD + 1, MAX_COORD + 1)] {
            region.start = start;
            region.end = end;
            assert!(region_landmark(&region).is_err());
        }
        region.start = 1;
        region.end = 1;
        region.chromosome = "Y".into();
        assert!(region_landmark(&region).is_err());
    }

    #[tokio::test]
    async fn coordinate_query_posts_native_form_and_returns_verified_gff() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};
        let mock = MockServer::start().await;
        let region = "X:2..7";
        let html = format!(
            "<input value=\"Get ALL-in-one GFF file\"><pre><table><tr><td><h4>{region}<p></h4></td></tr><tr><td>X\t.\tgene\t2\t7\t.\t+\t.\tName=A</td></tr></table></pre><footer><strong id=\"release\">version {RELEASE}, released September 2026</strong></footer>"
        );
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(html, "text/html"))
            .expect(1)
            .mount(&mock)
            .await;
        let params = serde_json::from_value(json!({"source":"feature_mapper","feature_mapper_types":["Gene"],"include_overlaps":true,"region":{"chromosome":"X","start":2,"end":7}})).unwrap();
        let result = crate::output::result_json(
            &run_at(&Limits::new(), RELEASE, params, &mock.uri())
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(result["gff"], "X\t.\tgene\t2\t7\t.\t+\t.\tName=A\n");
        assert_eq!(result["landmarks"][0]["id"], region);
        assert_eq!(result["landmarks"][0]["status"], "matched");
        let requests = mock.received_requests().await.unwrap();
        let form: std::collections::BTreeMap<_, _> = url::form_urlencoded::parse(&requests[0].body)
            .into_owned()
            .collect();
        for (key, value) in [
            ("xfield1", region),
            ("interval", "within"),
            ("objtype", "gene"),
            ("mode", "gff"),
            ("species", "dmel"),
            ("overlap", "yes"),
        ] {
            assert_eq!(form.get(key).map(String::as_str), Some(value));
        }
    }

    #[test]
    fn exact_gff_text_and_distinct_native_empty_states() {
        let mapping = parse(PAGE, IDS, RELEASE).unwrap();
        assert_eq!(mapping.gff, "X\t.\tgene\t2\t7\t.\t+\t.\tName=A & B < C\n");
        assert_eq!(mapping.gff_rows, 1);
        assert!(matches!(mapping.landmarks[0].status, Status::Matched));
        assert!(matches!(
            mapping.landmarks[1].status,
            Status::NoMatchingFeatures
        ));
        assert!(matches!(
            mapping.landmarks[2].status,
            Status::LandmarkUnmapped
        ));
        assert_eq!(mapping.landmarks[2].first_gff_row, 1);
    }

    #[test]
    fn malformed_or_unexpected_landmark_scopes_fail_closed() {
        assert!(parse(PAGE, &IDS[..2], RELEASE).is_none());
        assert!(parse(PAGE, &[IDS[1], IDS[0], IDS[2]], RELEASE).is_none());
        assert!(parse(&PAGE.replace("</pre>", ""), IDS, RELEASE).is_none());
        assert!(parse(&PAGE.replace("Name=A", "<i>Name=A</i>"), IDS, RELEASE).is_none());
        assert!(
            parse(
                &PAGE.replace("Get ALL-in-one GFF file", "another page"),
                IDS,
                RELEASE
            )
            .is_none()
        );
    }

    #[test]
    fn requires_complete_visible_footer_and_unique_rows() {
        assert!(parse(PAGE, IDS, "FB2026_02").is_none());
        let marker =
            "<strong id=\"release\">version FB2026_03, released September 17, 2026</strong>";
        let commented = PAGE.replace(marker, &format!("<!--{marker}-->"));
        assert!(parse(&commented, IDS, RELEASE).is_none());
        let incomplete = PAGE.split_once(", released").unwrap().0;
        assert!(parse(incomplete, IDS, RELEASE).is_none());
        let duplicate = PAGE.replace("</pre>", "</pre><pre><table></table></pre>");
        assert!(parse(&duplicate, IDS, RELEASE).is_none());
        let hidden = PAGE.replace("</tr></table>", "</tr><template><tr><td>X\t.\tgene\t2\t7\t.\t+\t.\tName=hidden</td></tr></template></table>");
        assert!(parse(&hidden, IDS, RELEASE).is_none());
        let degraded = PAGE.replace(
            "Note that symbol/ID searches are case sensitive",
            "Lookup backend unavailable",
        );
        assert!(parse(&degraded, IDS, RELEASE).is_none());
    }

    #[test]
    fn rejects_hidden_provenance_and_non_genomic_positions() {
        let hidden_footer = PAGE.replace("<footer>", "<footer hidden>");
        assert!(parse(&hidden_footer, IDS, RELEASE).is_none());
        let hidden_wrapper = PAGE
            .replace("<footer>", "<footer><div hidden><div></div>")
            .replace("</footer>", "</div></footer>");
        assert!(parse(&hidden_wrapper, IDS, RELEASE).is_none());
        let outside_template = PAGE
            .replace(
                "<footer>",
                "<footer><div hidden><template></div></template>",
            )
            .replace("</footer>", "</div></footer>");
        assert!(parse(&outside_template, IDS, RELEASE).is_none());
        let ancestor_template = PAGE
            .replace(
                "<footer>",
                "<div hidden><template></div></template><footer>",
            )
            .replace("</footer>", "</footer></div>");
        assert!(parse(&ancestor_template, IDS, RELEASE).is_none());
        let hidden_release = PAGE.replace("<strong id=", "<strong hidden id=");
        assert!(parse(&hidden_release, IDS, RELEASE).is_none());
        let extra = PAGE.replace("</pre>", "</pre><pre/><table></table></pre>");
        assert!(parse(&extra, IDS, RELEASE).is_none());
        for bad in ["?\t7", "0\t7", "8\t7"] {
            let invalid = PAGE.replace("2\t7", bad);
            assert!(parse(&invalid, IDS, RELEASE).is_none());
        }
    }

    #[test]
    fn selectable_native_labels_are_unique_and_landmark_ids_are_exact() {
        let options: std::collections::BTreeMap<_, _> = choices().collect();
        assert_eq!(options.len(), 50);
        assert_eq!(options["mRNA (transcript)"], "mRNA");
        assert_eq!(options["Indels"], "deletion insertion_site");
        assert!(IDS.iter().all(|id| exact_id(id)));
        assert!(!exact_id("FBGN0004647"));
        assert!(!exact_id("FBgn0004647,FBgn0000490"));
    }
}
