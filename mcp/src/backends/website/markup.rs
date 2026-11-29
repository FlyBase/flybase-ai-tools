//! HTML5 tokens for complete result elements emitted by FlyBase.
use html5gum::{Error as HtmlError, StartTag, Token};

// The website emits complete, explicit elements in these responses. Use HTML5
// tokens for character references and raw-text elements, and require closure
// and nesting for each selected result element.
pub(crate) fn html_tokens(html: &str) -> impl Iterator<Item = Token> + '_ {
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

pub(crate) fn attr<'a>(tag: &'a StartTag<()>, name: &[u8]) -> Option<&'a str> {
    std::str::from_utf8(tag.attributes.get(name)?.value.as_slice()).ok()
}

pub(crate) fn element(tokens: &mut impl Iterator<Item = Token>, name: &[u8]) -> Option<Vec<Token>> {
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

pub(crate) fn element_text(tokens: &[Token]) -> Option<String> {
    let mut text = String::new();
    for token in tokens {
        if let Token::String(value) = token {
            text.push_str(std::str::from_utf8(value.value.as_slice()).ok()?);
        }
    }
    Some(text)
}
