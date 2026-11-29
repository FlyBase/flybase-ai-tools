pub(super) mod run;

use super::{Envelope, ToolResult, invalid, templates::is_menu_target};
use rmcp::model::CallToolResult;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

const MAX_BYTES: usize = 16 * 1024;
const MAX_LINES: usize = 128;

/// Work with the portable UTF-8 file used by website QueryBuilder.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SavedQuery {
    /// Execute a single-class saved query against the release index. Supports primary IDs, simple alphanumeric symbols, integer comparisons and supported NULL checks. Allows paging and within_ids. Uses the file species or Dmel when omitted, including with within_ids.
    Run {
        /// UTF-8 QueryBuilder text, up to 16 KiB and 128 lines after newline normalization. Start the first completed segment with AND.
        query_text: String,
    },
    /// Open a saved query for inspection or editing. Browser upload references require their original session.
    Open {
        /// UTF-8 QueryBuilder text, up to 16 KiB and 128 lines after newline normalization.
        query_text: String,
    },
    /// Make a website-importable file from the ordered lines returned by open or new.
    Save { document: Document },
    /// Start a fresh empty document. Defaults to the website target fbgn and species Dmel.
    New {
        target: Option<String>,
        species: Option<String>,
    },
}

#[derive(Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Document {
    /// Ordered lines. Preserve comments and settings when editing the segment list.
    #[schemars(length(max = 128))]
    lines: Vec<Line>,
}

#[derive(Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Line {
    Blank {},
    /// Text following the # marker.
    Comment {
        text: String,
    },
    Setting {
        name: Setting,
        value: String,
    },
    /// Six native columns in file order. Keep the field prefix when supplied by the website.
    Segment {
        /// AND, OR, or BUT NOT. Empty and dash are preserved for unfinished website queries.
        join: String,
        source: String,
        field: String,
        label: String,
        value: String,
        /// Website case flag: yes or no. Empty and dash are allowed in unfinished queries.
        case_flag: String,
    },
}

#[derive(Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Setting {
    Target,
    Output,
    Format,
    Species,
    Guistyle,
    Description,
    Keyword,
    Keywords,
}

impl Setting {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "target" => Self::Target,
            "output" => Self::Output,
            "format" => Self::Format,
            "species" => Self::Species,
            "guistyle" => Self::Guistyle,
            "description" => Self::Description,
            "keyword" => Self::Keyword,
            "keywords" => Self::Keywords,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Self::Target => "target",
            Self::Output => "output",
            Self::Format => "format",
            Self::Species => "species",
            Self::Guistyle => "guistyle",
            Self::Description => "description",
            Self::Keyword => "keyword",
            Self::Keywords => "keywords",
        }
    }
}

fn target(code: &str) -> bool {
    let code = code.to_ascii_lowercase();
    is_menu_target(&code) || code == "fblc"
}

fn portable_source(value: &str) -> bool {
    target(value) || matches!(value, "go" | "expression" | "gbrowse")
}

fn validate_segment(
    join: &str,
    source: &str,
    field: &str,
    case_flag: &str,
) -> Result<(), &'static str> {
    if !matches!(join, "AND" | "OR" | "BUT NOT" | "-" | "")
        || !matches!(case_flag, "yes" | "no" | "-" | "")
    {
        return Err(
            "join must be AND, OR or BUT NOT, and case_flag must be yes or no; empty or dash are allowed in unfinished segments",
        );
    }
    if source == "upload" {
        return Err("uploaded ID lists require the original website session");
    }
    if !(portable_source(source) || matches!(source, "" | "-" | "undefined")) {
        return Err("unknown segment source");
    }
    if matches!(field, "" | "-" | "undefined") {
        return Ok(());
    }
    let bare = if let Some((prefix, rest)) = field.split_once('-') {
        if prefix == "upload" {
            return Err("uploaded ID lists require the original website session");
        }
        if !(portable_source(prefix) || prefix == "Expression") {
            return Err("unknown field prefix");
        }
        rest
    } else {
        field
    };
    let mut bs = bare.bytes();
    if !bs
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        || !bs.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
    {
        return Err("invalid segment field");
    }
    Ok(())
}

impl Line {
    fn parse(line: &str) -> Result<Self, &'static str> {
        if line.is_empty() {
            return Ok(Self::Blank {});
        }
        if let Some(text) = line.strip_prefix('#') {
            return Ok(Self::Comment { text: text.into() });
        }
        if !line.contains('\t')
            && let Some((name, value)) = line.split_once('=')
            && let Some(name) = Setting::parse(name)
        {
            match name {
                Setting::Target if !target(value) => return Err("unsupported output target"),
                Setting::Output if value != "HitList" => return Err("unsupported output mode"),
                Setting::Format if value.bytes().any(|b| b.is_ascii_control()) => {
                    return Err("invalid format value");
                }
                Setting::Species
                    if value.len() > 64
                        || !value.starts_with(|c: char| c.is_ascii_alphabetic())
                        || !value
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) =>
                {
                    return Err("invalid species selector");
                }
                _ => (),
            }
            return Ok(Self::Setting {
                name,
                value: value.into(),
            });
        }
        if line.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return Err("unsupported control character");
        }
        let mut columns = line.split('\t');
        let [
            Some(join),
            Some(source),
            Some(field),
            Some(label),
            Some(value),
            Some(case_flag),
        ] = std::array::from_fn(|_| columns.next())
        else {
            return Err("expected a setting or six segment columns");
        };
        if columns.next().is_some() {
            return Err("expected six segment columns");
        }
        validate_segment(join, source, field, case_flag)?;
        Ok(Self::Segment {
            join: join.into(),
            source: source.into(),
            field: field.into(),
            label: label.into(),
            value: value.into(),
            case_flag: case_flag.into(),
        })
    }

    fn render(&self) -> ToolResult<String> {
        let line = match self {
            Self::Blank {} => String::new(),
            Self::Comment { text } => format!("#{text}"),
            Self::Setting { name, value } => format!("{}={value}", name.name()),
            Self::Segment {
                join,
                source,
                field,
                label,
                value,
                case_flag,
            } => [join.as_str(), source, field, label, value, case_flag].join("\t"),
        };
        if line.contains(['\r', '\n']) {
            return Err(invalid(
                "saved_query.document",
                "each entry describes one line",
            ));
        }
        Ok(line)
    }
}

impl Document {
    fn open(text: &str) -> ToolResult<Self> {
        // A CRLF costs at most one extra transport byte for each accepted line.
        if text.len() > MAX_BYTES + MAX_LINES {
            return Err(invalid(
                "saved_query",
                "maximum normalized query file size is 16 KiB",
            ));
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let needs_final_lf = !normalized.is_empty() && !normalized.ends_with('\n');
        if normalized.len() + usize::from(needs_final_lf) > MAX_BYTES {
            return Err(invalid(
                "saved_query",
                "maximum normalized query file size is 16 KiB",
            ));
        }
        let mut lines = vec![];
        for (index, line) in normalized.split_terminator('\n').enumerate() {
            if index >= MAX_LINES {
                return Err(invalid("saved_query", "maximum of 128 lines"));
            }
            lines.push(
                Line::parse(line)
                    .map_err(|why| invalid("saved_query", format!("line {}: {why}", index + 1)))?,
            );
        }
        Ok(Self { lines })
    }

    fn text(&self) -> ToolResult<String> {
        if self.lines.len() > MAX_LINES {
            return Err(invalid("saved_query.document", "maximum of 128 lines"));
        }
        let mut text = String::new();
        for line in &self.lines {
            let value = line.render()?;
            if text.len() + value.len() + 1 > MAX_BYTES {
                return Err(invalid(
                    "saved_query",
                    "maximum normalized query file size is 16 KiB",
                ));
            }
            text.push_str(&value);
            text.push('\n');
        }
        Ok(text)
    }
}

pub(super) enum RequestResult {
    File(CallToolResult),
    Execute(String),
}

impl SavedQuery {
    pub(super) fn respond(self, release: &str) -> ToolResult<RequestResult> {
        let document = match self {
            Self::Run { query_text } => return Ok(RequestResult::Execute(query_text)),
            Self::Open { query_text } => Document::open(&query_text)?,
            Self::Save { document } => document,
            Self::New { target, species } => {
                let settings = [
                    (Setting::Target, target.unwrap_or_else(|| "fbgn".into())),
                    (Setting::Output, "HitList".into()),
                    (Setting::Format, "-".into()),
                    (Setting::Species, species.unwrap_or_else(|| "Dmel".into())),
                    (Setting::Guistyle, "1".into()),
                ];
                Document {
                    lines: settings
                        .into_iter()
                        .map(|(name, value)| Line::Setting { name, value })
                        .collect(),
                }
            }
        };
        let text = document.text()?;
        // A serialized edit must decode to exactly the same line types and values.
        // This also rejects extra delimiters embedded in a submitted segment or setting.
        let roundtrip = Document::open(&text)?;
        if roundtrip != document {
            return Err(invalid(
                "saved_query.document",
                "edited lines cannot be represented in QueryBuilder's file format",
            ));
        }
        Ok(RequestResult::File(
            Envelope::new(super::TOOL, release)
                .summary("Portable QueryBuilder document and website-importable UTF-8 query text.")
                .field("document", json!(document))
                .field("query_text", json!(text))
                .field("bytes", json!(text.len()))
                .finish(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(text: &str) -> ToolResult<RequestResult> {
        SavedQuery::Open {
            query_text: text.into(),
        }
        .respond("FB_TEST")
    }

    #[test]
    fn file_limits_cover_normalized_bytes_and_lines() {
        let last_line = format!("#{}", "a".repeat(MAX_BYTES - 2));
        assert!(open(&(last_line.clone() + "\r\n")).is_ok());
        assert!(open(&(last_line.clone() + "\n")).is_ok());
        assert!(open(&(last_line.clone() + "x\r\n")).is_err());
        for (count, ok) in [(MAX_LINES, true), (MAX_LINES + 1, false)] {
            let document = Document {
                lines: (0..count).map(|_| Line::Blank {}).collect(),
            };
            assert_eq!(SavedQuery::Save { document }.respond("FB_TEST").is_ok(), ok);
        }
        assert!(open(&last_line).is_ok());
        assert!(open(&(last_line + "a")).is_err());
        assert!(open(&"\n".repeat(MAX_LINES)).is_ok());
        assert!(open(&"\n".repeat(MAX_LINES + 1)).is_err());
        assert!(open(&"\r\n".repeat(MAX_LINES)).is_ok());
        assert_eq!(Document::open("\n").unwrap().text().unwrap(), "\n");
    }

    #[test]
    fn saved_settings_and_segment_context_follow_website_grammar() {
        for accepted in [
            "target=fblc",
            "species=Dmel-test",
            "description=a\0b",
            "# a\0b",
            "AND\tgo\tid\tCV term\tGO:0007219\tno",
            "OR\tgbrowse\tundefined\tmap\tX\t-",
            "BUT NOT\texpression\tExpression-stage\tstage\tlarva\tyes",
        ] {
            assert!(open(accepted).is_ok(), "{accepted:?}");
        }
        for rejected in [
            "AND\tfbgn\tupload-local\tIDs\tids_from_file\tno",
            "target=xx",
            "output=Other",
            "species=2Dmel",
            "format=a\0b",
            "and\tfbgn\tfbgn-SYMBOL\tGene\tAdh\tno",
            "AND\tfbgn\tfbgn-SYMBOL\tGene\tAdh\tfalse",
            "AND\tfbgn\tfbgn-SYMBOL\tGene\tAd\0h\tyes",
        ] {
            assert!(open(rejected).is_err(), "{rejected:?}");
        }
        for (target, species, ok) in [
            ("fbst", "all", true),
            ("xx", "Dmel", false),
            ("fbgn", "bad species", false),
        ] {
            let result = SavedQuery::New {
                target: Some(target.into()),
                species: Some(species.into()),
            }
            .respond("FB_TEST");
            assert_eq!(result.is_ok(), ok);
        }
    }

    #[test]
    fn submitted_lines_cannot_change_type_or_column_boundaries() {
        for line in [
            json!({"kind":"segment","join":"#","source":"fbgn","field":"SYMBOL","label":"Gene","value":"Adh","case_flag":"no"}),
            json!({"kind":"setting","name":"description","value":"value\twith tab"}),
            json!({"kind":"segment","join":"AND","source":"fbgn","field":"SYMBOL","label":"Gene","value":"Adh\tN","case_flag":"no"}),
        ] {
            let save: SavedQuery =
                serde_json::from_value(json!({"action":"save","document":{"lines":[line]}}))
                    .unwrap();
            assert!(save.respond("FB_TEST").is_err());
        }
    }
}
