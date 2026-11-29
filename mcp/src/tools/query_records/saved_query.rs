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
    /// Open a saved query for inspection or editing. Browser upload references require their original session.
    Open { query_text: String },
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
        join: String,
        source: String,
        field: String,
        label: String,
        value: String,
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
        return Err("invalid segment join or case flag");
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
        if text.len() > MAX_BYTES {
            return Err(invalid("saved_query", "maximum query file size is 16 KiB"));
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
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

impl SavedQuery {
    pub(super) fn respond(self, release: &str) -> ToolResult<CallToolResult> {
        let document = match self {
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
        Ok(Envelope::new(super::TOOL, release)
            .summary("Portable QueryBuilder document and website-importable UTF-8 query text.")
            .field("document", json!(document))
            .field("query_text", json!(text))
            .field("bytes", json!(text.len()))
            .finish())
    }
}
