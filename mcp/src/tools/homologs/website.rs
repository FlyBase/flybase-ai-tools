use super::{
    HomologForm, HomologResults, MAX_RESULT_BYTES, MAX_ROW_BYTES, MAX_ROWS, QueryGene, Species,
    TOOL, limit_error, unavailable, valid_targets,
};
use crate::{backends::website, error::ToolResult};
use html5gum::{DefaultEmitter, StartTag, Token, Tokenizer};
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;
use url::Url;

const ENDPOINT: website::SearchEndpoint = website::SearchEndpoint::Homologs;
const BACKEND_PATH: &str = "/cgi-bin/orthosearch.pl";
const OUTER_TABLE: &str = "table table-condensed table-hover table-bordered small";
const FOOTER_END: &str = "<!-- end footer.tx -->";
const MAX_BODY: usize = 8 * 1024 * 1024;
static SPECIES_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\w{4}\\").expect("valid native species prefix"));

pub(super) async fn fetch(release: &str, form: &HomologForm) -> ToolResult<HomologResults> {
    metrics::counter!("flybase_mcp_homologs_website_requests_total").increment(1);
    let response = ENDPOINT
        .request(TOOL, None)?
        .form(&form.fields())
        .send()
        .await
        .map_err(|_| website::unavailable(TOOL, "could not reach FlyBase Homologs"))?;
    website::check_content_type(TOOL, &response, "text/html")?;
    let html = website::body(TOOL, response, MAX_BODY).await?;
    parse(&html, release, form)
}

pub(super) fn tsv_link(form: &HomologForm, output_species: &[Species]) -> Option<String> {
    let mut form = form.clone();
    form.output_species = output_species.to_vec();
    let mut url = Url::parse(ENDPOINT.url()).ok()?;
    url.query_pairs_mut()
        .extend_pairs(form.fields())
        .append_pair("format", "tsv");
    Some(url.into())
}

#[derive(Default)]
struct Cell {
    text: String,
    links: Vec<String>,
    header: bool,
}

fn attr<'a>(tag: &'a StartTag<()>, name: &[u8]) -> Option<&'a str> {
    std::str::from_utf8(tag.attributes.get(name)?.value.as_slice()).ok()
}

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn safe_link(href: &str) -> Option<String> {
    if href.len() > 2048 || href.contains('\\') {
        return None;
    }
    let url = if href.starts_with('/') && !href.starts_with("//") {
        Url::parse(ENDPOINT.url()).ok()?.join(href).ok()?
    } else {
        Url::parse(href).ok()?
    };
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.into())
}

fn cell(tokens: &mut impl Iterator<Item = Token>, name: &[u8]) -> Option<Cell> {
    let mut cell = Cell {
        header: name == b"th",
        ..Cell::default()
    };
    let mut nested = Vec::new();
    for token in tokens {
        match token {
            Token::String(text) => cell
                .text
                .push_str(std::str::from_utf8(text.value.as_slice()).ok()?),
            Token::StartTag(tag) => {
                match tag.name.as_slice() {
                    b"a" => {
                        cell.links.push(safe_link(attr(&tag, b"href")?)?);
                        if cell.links.len() > 16 {
                            return None;
                        }
                    }
                    b"br" => {
                        cell.text.push(' ');
                        continue;
                    }
                    b"span" | b"i" | b"b" | b"sub" | b"sup" | b"em" | b"strong" => {}
                    _ => return None,
                }
                if tag.self_closing || nested.len() == 16 {
                    return None;
                }
                nested.push(tag.name);
            }
            Token::EndTag(tag) if tag.name.as_slice() == name && nested.is_empty() => {
                cell.text = normalized(&cell.text);
                return Some(cell);
            }
            Token::EndTag(tag) if nested.last() == Some(&tag.name) => {
                nested.pop();
            }
            _ => return None,
        }
        if cell.text.len() > MAX_ROW_BYTES {
            return None;
        }
    }
    None
}

fn whitespace(token: &Token) -> bool {
    matches!(token, Token::String(value) if value.value.as_slice().iter().all(u8::is_ascii_whitespace))
}

fn download_form(
    tokens: &mut impl Iterator<Item = Token>,
    form: &HomologForm,
) -> Option<Option<Vec<Species>>> {
    let mut fields = Vec::new();
    loop {
        match tokens.next()? {
            Token::StartTag(tag) if tag.name.as_slice() == b"input" => {
                if attr(&tag, b"type") != Some("hidden") || fields.len() >= 20 {
                    return None;
                }
                let name = attr(&tag, b"name")?.to_owned();
                let value = attr(&tag, b"value")?.to_owned();
                fields.push((name, value));
            }
            Token::EndTag(tag) if tag.name.as_slice() == b"form" => break,
            Token::StartTag(tag) if tag.name.as_slice() == b"form" => return None,
            Token::Error(_) => return None,
            _ => {}
        }
    }
    let values = |name: &str| {
        fields
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect::<Vec<_>>()
    };
    match values("format").as_slice() {
        [] => return Some(None), // The weak-score toggle form.
        ["tsv"] => {}
        _ => return None,
    }
    let targets: Vec<_> = values("homologoutput")
        .into_iter()
        .map(Species::from_code)
        .collect::<Option<_>>()?;
    let targets_match = valid_targets(&targets)
        && (form.output_species.is_empty()
            || (targets.len() == form.output_species.len()
                && targets
                    .iter()
                    .all(|target| form.output_species.contains(target))));
    (values("homolog") == [form.query.as_str()]
        && values("homologinput") == [form.input_species.code()]
        && values("mode") == ["diopt"]
        && targets_match
        && if form.exclude_weak {
            values("filterweak") == ["1"]
        } else {
            values("filterweak").is_empty()
        })
    .then_some(Some(targets))
}

fn row(tokens: &mut impl Iterator<Item = Token>) -> Option<Vec<Cell>> {
    let mut cells = Vec::new();
    while let Some(token) = tokens.next() {
        match token {
            Token::StartTag(tag)
                if matches!(tag.name.as_slice(), b"td" | b"th") && !tag.self_closing =>
            {
                cells.push(cell(tokens, tag.name.as_slice())?);
                if cells.len() > 8 {
                    return None;
                }
            }
            Token::EndTag(tag) if tag.name.as_slice() == b"tr" => return Some(cells),
            token if whitespace(&token) => {}
            _ => return None,
        }
    }
    None
}

fn species_of(label: &str) -> Option<Species> {
    let scientific = label.split_once(" (").map_or(label, |(name, _)| name);
    Species::from_label(scientific)
}

fn query_gene(c: &Cell, form: &HomologForm) -> Option<QueryGene> {
    let context = c.text.strip_prefix("Search Term:")?;
    let (shown, description) = context.split_once(" Species: ")?;
    let shown = shown.trim();
    if !shown.is_empty() && shown != form.query && shown != native_context(form) {
        return None;
    }
    let (species, rest) = description.split_once(" Gene: ")?;
    let species = species_of(species)?;
    let (symbol, _) = rest.split_once(" Gene Reports:")?;
    let symbol = symbol.trim();
    let (symbol, by_synonym) = match symbol.strip_suffix(" (by synonym)") {
        Some(symbol) => (symbol, true),
        None => (symbol, false),
    };
    if species != form.input_species || symbol.is_empty() || symbol.len() > 256 {
        return None;
    }
    Some(QueryGene {
        symbol: symbol.into(),
        species,
        by_synonym,
        gene_reports: c.links.clone(),
    })
}

fn native_context(form: &HomologForm) -> String {
    let submitted = if form.input_species == Species::Hsap && form.query.starts_with("MIM") {
        format!("O{}", form.query)
    } else {
        form.query.clone()
    };
    SPECIES_PREFIX.replace(&submitted, "").into_owned()
}

fn empty_context(c: &Cell, form: &HomologForm) -> bool {
    let name = native_context(form);
    ["ortholog", "homolog"].into_iter().any(|noun| {
        c.text == format!(
            "Search Term: {name} - Search has no results; either there is no {noun} in the targeted species, or the input was not a valid gene symbol or ID."
        )
    })
}

fn score(value: &str) -> Option<(Option<u32>, Option<u32>)> {
    if value.is_empty() {
        return Some((None, None));
    }
    let (score, max) = value.split_once(" of ")?;
    let (score, max) = (score.parse().ok()?, max.parse().ok()?);
    (score > 0 && score <= max).then_some((Some(score), Some(max)))
}

fn flag(value: &str) -> Option<Option<bool>> {
    match value.strip_suffix(" (+)").unwrap_or(value) {
        "" => Some(None),
        "Yes" => Some(Some(true)),
        "No" => Some(Some(false)),
        _ => None,
    }
}

fn one_link(cell: &Cell, host: &str, path: &str) -> Option<String> {
    let [link] = cell.links.as_slice() else {
        return None;
    };
    let parsed = Url::parse(link).ok()?;
    let expected_path = if path.ends_with('/') {
        parsed.path().starts_with(path)
    } else {
        parsed.path() == path
    };
    (parsed.host_str() == Some(host) && expected_path).then(|| link.clone())
}

fn pair(gene: &QueryGene, species: Species, cells: &[Cell], excluding_weak: bool) -> Option<Value> {
    let [
        symbol,
        reports,
        points,
        best,
        reverse,
        sources,
        align,
        transgene,
    ] = cells
    else {
        return None;
    };
    if symbol.text.is_empty() || symbol.text.len() > 256 {
        return None;
    }
    let (score, max_score) = score(&points.text)?;
    if excluding_weak && score.is_none_or(|value| value < 3) {
        return None;
    }
    let methods: Vec<_> = sources
        .text
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect();
    let is_paralog = species == gene.species;
    let reverse_search = if is_paralog {
        None
    } else {
        Some(one_link(reverse, "flybase.org", BACKEND_PATH)?)
    };
    let transgene_in_fly = if transgene.links.is_empty() {
        None
    } else {
        Some(one_link(transgene, "flybase.org", "/reports/")?)
    };
    Some(json!({
        "query_gene": gene,
        "species": species,
        "symbol": symbol.text,
        "score": score,
        "max_score": max_score,
        "best_score": flag(&best.text)?,
        "best_score_rev": flag(&reverse.text)?,
        "methods": methods,
        "gene_reports": reports.links,
        "is_paralog": is_paralog,
        "reverse_search": reverse_search,
        "alignment": one_link(align, "www.flyrnai.org", "/cgi-bin/DRSC_prot_align.pl")?,
        "transgene_in_fly": transgene_in_fly,
    }))
}

fn headings(cells: &[Cell], first: bool) -> Option<Option<String>> {
    if !cells.iter().all(|c| c.header) {
        return None;
    }
    let texts: Vec<&str> = cells.iter().map(|c| c.text.as_str()).collect();
    if first {
        let ["Gene", "Gene Reports", data, "Transgene in Fly"] = texts.as_slice() else {
            return None;
        };
        let version = data.strip_prefix("Via DIOPT (v")?.strip_suffix(')')?;
        (version.len() <= 16
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit())))
        .then(|| Some(version.to_owned()))
    } else {
        (texts == ["Score", "Best Score", "Best Rev Score", "Source", "Align"]).then_some(None)
    }
}

fn parse_table(
    tokens: &mut impl Iterator<Item = Token>,
    form: &HomologForm,
    output_species: Vec<Species>,
) -> ToolResult<HomologResults> {
    let mut result = HomologResults {
        version: None,
        output_species,
        matches: Vec::new(),
        weight: 512,
    };
    let mut current = None;
    let mut target = None;
    let mut headers = 0;
    let mut explicit_empty = false;
    let mut section_has_pair = false;
    let mut rows = 0;
    while let Some(token) = tokens.next() {
        match token {
            Token::StartTag(tag) if tag.name.as_slice() == b"tr" && !tag.self_closing => {
                rows += 1;
                if rows > MAX_ROWS {
                    return Err(limit_error());
                }
                let cells = row(tokens).ok_or_else(unavailable)?;
                let class = attr(&tag, b"class").unwrap_or_default();
                match (class, cells.as_slice()) {
                    ("context_tr", [context])
                        if (current.is_none() || section_has_pair) && !explicit_empty =>
                    {
                        if context.header {
                            return Err(unavailable());
                        }
                        current = query_gene(context, form);
                        if current.is_none() {
                            explicit_empty = rows == 1 && empty_context(context, form);
                            if !explicit_empty {
                                return Err(unavailable());
                            }
                        }
                        target = None;
                        section_has_pair = false;
                        headers = 0;
                    }
                    ("headings_tr", cells) if current.is_some() && headers < 2 => {
                        let version = headings(cells, headers == 0).ok_or_else(unavailable)?;
                        if let Some(version) = version {
                            if result.version.as_ref().is_some_and(|v| *v != version) {
                                return Err(unavailable());
                            }
                            result.version = Some(version);
                        }
                        headers += 1;
                    }
                    ("" | "species_tr", [item]) if headers == 2 && !item.header => {
                        let species = species_of(&item.text).ok_or_else(unavailable)?;
                        if (species == form.input_species) != item.text.ends_with(" PARALOGS")
                            || (species == form.input_species) != class.is_empty()
                            || (species != form.input_species
                                && !result.output_species.contains(&species))
                        {
                            return Err(unavailable());
                        }
                        if target.is_some() && !section_has_pair {
                            return Err(unavailable());
                        }
                        target = Some(species);
                        section_has_pair = false;
                    }
                    ("", cells) if cells.len() == 8 && cells.iter().all(|c| !c.header) => {
                        let gene = current.as_ref().ok_or_else(unavailable)?;
                        let species = target.ok_or_else(unavailable)?;
                        let entry = pair(gene, species, cells, form.exclude_weak)
                            .ok_or_else(unavailable)?;
                        let packed = serde_json::to_string(&entry).map_err(|_| unavailable())?;
                        // A boxed string retains exactly its bytes. Charge for the
                        // row pointer and worst-case capacity slack of the vector.
                        let weight = packed.len() + 2 * std::mem::size_of::<Box<str>>();
                        if packed.len() > MAX_ROW_BYTES
                            || result.weight as usize + weight > MAX_RESULT_BYTES
                        {
                            return Err(limit_error());
                        }
                        result.weight += weight as u32;
                        result.matches.push(packed.into_boxed_str());
                        section_has_pair = true;
                    }
                    _ => return Err(unavailable()),
                }
            }
            Token::EndTag(tag) if tag.name.as_slice() == b"table" => {
                if !explicit_empty && !section_has_pair {
                    return Err(unavailable());
                }
                return Ok(result);
            }
            token if whitespace(&token) => {}
            _ => return Err(unavailable()),
        }
    }
    Err(unavailable())
}

fn parse(html: &str, release: &str, form: &HomologForm) -> ToolResult<HomologResults> {
    website::check_release(TOOL, html, release)?;
    if !html.trim_end().ends_with(FOOTER_END) {
        return Err(unavailable());
    }
    let mut emitter = DefaultEmitter::default();
    emitter.naively_switch_states(true);
    let mut tokens = Tokenizer::new_with_emitter(html, emitter).filter_map(Result::ok);
    let mut result = None;
    let mut templates = 0usize;
    let mut download_targets = None;
    while let Some(token) = tokens.next() {
        match token {
            Token::StartTag(tag) if tag.name.as_slice() == b"template" => templates += 1,
            Token::EndTag(tag) if tag.name.as_slice() == b"template" => {
                templates = templates.saturating_sub(1)
            }
            Token::StartTag(tag)
                if templates == 0
                    && tag.name.as_slice() == b"form"
                    && attr(&tag, b"action") == Some(BACKEND_PATH) =>
            {
                if let Some(targets) = download_form(&mut tokens, form).ok_or_else(unavailable)?
                    && download_targets.replace(targets).is_some()
                {
                    return Err(unavailable());
                }
            }
            Token::StartTag(tag)
                if templates == 0
                    && tag.name.as_slice() == b"table"
                    && attr(&tag, b"class") == Some(OUTER_TABLE) =>
            {
                if result.is_some() || tag.self_closing {
                    return Err(unavailable());
                }
                let targets = download_targets.clone().ok_or_else(unavailable)?;
                result = Some(parse_table(&mut tokens, form, targets)?);
            }
            _ => {}
        }
    }
    result.ok_or_else(unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTEXT: &str = "<tr class='context_tr'><td>Search Term: <span></span> Species: <span><i>Drosophila&nbsp;melanogaster</i> (Fruit fly)</span> Gene: <span>wg</span> Gene Reports: <a href='/reports/FBgn0284084'>FlyBase</a></td></tr>";
    const HEADINGS: &str = "<tr class='headings_tr'><th>Gene</th><th>Gene Reports</th><th>Via DIOPT (v9.0)</th><th>Transgene in Fly</th></tr><tr class='headings_tr'><th>Score</th><th>Best Score</th><th>Best Rev Score</th><th>Source</th><th>Align</th></tr>";
    const HUMAN: &str = "<tr class='species_tr'><td><b>Homo&nbsp;sapiens (Human)</b></td></tr>";
    const PAIR: &str = "<tr><td>WNT1</td><td><a href='https://www.ncbi.nlm.nih.gov/gene?term=7471'>NCBI</a></td><td>12 of 14</td><td>Yes</td><td>Yes <a href='/cgi-bin/orthosearch.pl?homolog=WNT1&amp;homologinput=Hsap'>(+)</a></td><td>Compara, OMA</td><td><a href='http://www.flyrnai.org/cgi-bin/DRSC_prot_align.pl?geneid1=7471&amp;geneid2=34009'>(+)</a></td><td><a href='/reports/FBgn0287270.html'>Yes</a></td></tr>";
    const EMPTY: &str = "<tr class='context_tr'><td>Search Term: <b>wg</b> - <span>Search has no results; either there is no ortholog in the targeted species, or the input was not a valid gene symbol or ID.</span></td></tr>";

    fn form() -> HomologForm {
        HomologForm {
            query: "wg".into(),
            input_species: Species::Dmel,
            output_species: vec![Species::Hsap],
            exclude_weak: true,
        }
    }

    fn document(rows: &str) -> String {
        format!(
            r#"<!DOCTYPE html><center><form method='post' action='{BACKEND_PATH}'>
              <input type='hidden' name='homolog' value='wg'><input type='hidden' name='homologinput' value='Dmel'>
              <input type='hidden' name='mode' value='diopt'><input type='hidden' name='homologoutput' value='Hsap'>
              <input type='hidden' name='format' value='tsv'><input type='hidden' name='filterweak' value='1'>
              <button type='submit'>Save results as tsv file</button></form>
              <table class='{OUTER_TABLE}'>{rows}</table></center><strong id="release">version FB2026_03, released September 17, 2026</strong>{FOOTER_END}"#
        )
    }

    #[test]
    fn parses_complete_results_and_native_links() {
        let decoded = parse(
            &document(&format!("{CONTEXT}{HEADINGS}{HUMAN}{PAIR}")),
            "FB2026_03",
            &form(),
        )
        .unwrap();
        assert_eq!(decoded.version.as_deref(), Some("9.0"));
        assert_eq!(decoded.matches.len(), 1);
        let value: Value = serde_json::from_str(&decoded.matches[0]).unwrap();
        assert_eq!(value["symbol"], "WNT1");
        assert_eq!(value["species"], "Hsap");
        assert_eq!(value["query_gene"]["symbol"], "wg");
        assert_eq!(value["score"], 12);
        assert_eq!(value["max_score"], 14);
        assert_eq!(value["methods"], json!(["Compara", "OMA"]));
        assert_eq!(value["best_score_rev"], true);
        assert_eq!(
            value["transgene_in_fly"],
            "https://flybase.org/reports/FBgn0287270.html"
        );
        let url = tsv_link(&form(), &decoded.output_species).unwrap();
        assert!(url.contains("filterweak=1") && url.contains("format=tsv"));
    }

    #[test]
    fn rejects_partial_wrong_release_or_unexpected_rows() {
        let good = document(&format!("{CONTEXT}{HEADINGS}{HUMAN}{PAIR}"));
        for malformed in [
            document(""),
            document(&format!("{CONTEXT}{HEADINGS}")),
            document(&format!("{CONTEXT}{HEADINGS}{HUMAN}")),
            document(&format!("{CONTEXT}{HEADINGS}{HUMAN}{PAIR}{HUMAN}")),
            document(&format!("{CONTEXT}{HEADINGS}{HUMAN}{HUMAN}{PAIR}")),
            document(&format!(
                "{CONTEXT}{HEADINGS}{HUMAN}{CONTEXT}{HEADINGS}{HUMAN}{PAIR}"
            )),
            good.replace(FOOTER_END, ""),
            good.replace("</table>", ""),
            good.replace("FB2026_03", "FB2026_02"),
            good.replace("Homo&nbsp;sapiens", "Mus&nbsp;musculus"),
            good.replace("12 of 14", "2 of 14"),
            good.replace("12 of 14", ""),
            good.replace(
                "Search Term: <span></span>",
                "Search Term: <span>dpp</span>",
            ),
            good.replace("name='homolog' value='wg'", "name='homolog' value='dpp'"),
            good.replace("name='filterweak' value='1'", "name='filterweak' value='0'"),
            good.replace("http://www.flyrnai.org", "https://unexpected.example"),
            good.replace("WNT1</td>", "WNT1<td>malformed</td></td>"),
        ] {
            assert!(parse(&malformed, "FB2026_03", &form()).is_err());
        }
        assert!(
            parse(&document(EMPTY), "FB2026_03", &form())
                .unwrap()
                .matches
                .is_empty()
        );
        assert!(
            parse(
                &document(EMPTY).replace("<b>wg</b>", "<b>N</b>"),
                "FB2026_03",
                &form()
            )
            .is_err()
        );
    }

    #[test]
    fn uses_native_default_targets_and_normalizes_empty_identifier_echo() {
        let mut params = form();
        params.output_species.clear();
        let good = document(&format!("{CONTEXT}{HEADINGS}{HUMAN}{PAIR}"));
        let result = parse(&good, "FB2026_03", &params).unwrap();
        assert_eq!(result.output_species, [Species::Hsap]);
        let download = tsv_link(&params, &result.output_species).unwrap();
        assert!(download.contains("homologoutput=Hsap"));
        let unexpected = good.replace("Homo&nbsp;sapiens", "Mus&nbsp;musculus");
        assert!(parse(&unexpected, "FB2026_03", &params).is_err());

        params.input_species = Species::Hsap;
        for (query, echo) in [
            ("MIM999999", "OMIM999999"),
            ("Hsap\\MIM999999", "MIM999999"),
        ] {
            params.query = query.into();
            let empty = document(&EMPTY.replace("<b>wg</b>", &format!("<b>{echo}</b>")))
                .replace(
                    "name='homologinput' value='Dmel'",
                    "name='homologinput' value='Hsap'",
                )
                .replace(
                    "name='homolog' value='wg'",
                    &format!("name='homolog' value='{query}'"),
                );
            assert!(
                parse(&empty, "FB2026_03", &params)
                    .unwrap()
                    .matches
                    .is_empty()
            );
        }
    }

    #[test]
    fn limits_weight_of_repeated_query_report_links() {
        let link = format!(
            "<a href='https://flybase.org/reports/{}'>FlyBase</a>",
            "x".repeat(1700)
        );
        let context = CONTEXT.replace("</td>", &format!("{}</td>", link.repeat(3)));
        let one = format!("{context}{HEADINGS}{HUMAN}{PAIR}");
        assert!(parse(&document(&one), "FB2026_03", &form()).is_ok());
        let rows = format!("{context}{HEADINGS}{HUMAN}{}", PAIR.repeat(1800));
        let error = parse(&document(&rows), "FB2026_03", &form()).err().unwrap();
        assert_eq!(error.code(), "limit_exceeded");
    }

    #[test]
    fn verifies_normalized_query_echo_and_preserves_native_target_order() {
        let mut params = form();
        params.query = "Dmel\\wg".into();
        params.output_species.push(Species::Mmus);
        let response = document(&format!("{CONTEXT}{HEADINGS}{HUMAN}{PAIR}"))
            .replace("name='homolog' value='wg'", "name='homolog' value='Dmel\\wg'")
            .replace("Search Term: <span></span>", "Search Term: <span>wg</span>")
            .replace(
                "<input type='hidden' name='homologoutput' value='Hsap'>",
                "<input type='hidden' name='homologoutput' value='Mmus'><input type='hidden' name='homologoutput' value='Hsap'>",
            );
        let result = parse(&response, "FB2026_03", &params).unwrap();
        assert_eq!(result.output_species, [Species::Mmus, Species::Hsap]);
        assert_eq!(result.matches.len(), 1);
        let download = tsv_link(&params, &result.output_species).unwrap();
        assert!(download.contains("homologoutput=Mmus&homologoutput=Hsap"));
    }
}
