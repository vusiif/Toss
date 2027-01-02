//! Convert XHTML blocks to the terminal reader's document model.

use std::mem;
use std::path::PathBuf;

use doxx::DocumentElement;
use doxx::document::FormattedRun;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use super::BookError;

pub(super) struct Chapter {
    pub title: Option<String>,
    pub elements: Vec<DocumentElement>,
}

pub(super) fn read(
    bytes: &[u8],
    block_limit: usize,
    mut image: impl FnMut(&str) -> Option<PathBuf>,
) -> Result<Chapter, BookError> {
    let mut reader = Reader::from_reader(bytes);
    let mut depth: usize = 0;
    let mut body = None;
    let mut saw_body = false;
    let mut skip = None;
    let mut title_depth = None;
    let mut title = Text::default();
    let mut text = Text::default();
    let mut elements = Vec::new();

    loop {
        match reader.read_event().map_err(|err| err.to_string())? {
            Event::Start(tag) => {
                depth += 1;
                if depth > 256 {
                    return Err(BookError::Limit(
                        "XHTML nesting exceeds the supported depth".into(),
                    ));
                }
                if skip.is_some() {
                    continue;
                }
                let local = tag.local_name();
                match local.as_ref() {
                    "body" if !saw_body => {
                        body = Some(depth);
                        saw_body = true;
                    }
                    "title" if !saw_body && title.value.is_empty() => title_depth = Some(depth),
                    name if ignored(name) => skip = Some(depth),
                    _ if body.is_some() => {
                        start_tag(&tag, &mut text, &mut elements, &mut image)?;
                    }
                    _ => {}
                }
            }
            Event::Empty(tag) if body.is_some() && skip.is_none() => {
                start_tag(&tag, &mut text, &mut elements, &mut image)?;
            }
            Event::End(tag) => {
                if skip == Some(depth) {
                    skip = None;
                } else if skip.is_none()
                    && body.is_some()
                    && (body == Some(depth) || is_block(tag.local_name().as_ref()))
                {
                    text.flush(&mut elements);
                    if body == Some(depth) {
                        body = None;
                    }
                }
                if title_depth == Some(depth) {
                    title_depth = None;
                }
                depth = depth.saturating_sub(1);
            }
            Event::Text(value) if skip.is_none() && (body.is_some() || title_depth.is_some()) => {
                let value = value.xml_content(XmlVersion::default());
                if title_depth.is_some() {
                    title.push(&value);
                } else {
                    text.push(&value);
                }
            }
            Event::CData(value) if skip.is_none() && body.is_some() => {
                text.push(&value);
            }
            Event::GeneralRef(reference)
                if skip.is_none() && (body.is_some() || title_depth.is_some()) =>
            {
                let target = if title_depth.is_some() {
                    &mut title
                } else {
                    &mut text
                };
                if let Some(character) = reference
                    .resolve_char_ref()
                    .map_err(|err| err.to_string())?
                {
                    target.push(character.encode_utf8(&mut [0; char::MAX_LEN_UTF8]));
                } else {
                    let name: &str = &reference;
                    if let Some(value) = named_entity(name) {
                        target.push(value);
                    } else {
                        target.push("&");
                        target.push(name);
                        target.push(";");
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        if elements.len() > block_limit {
            return Err(BookError::Limit(
                "EPUB exceeds its content block budget".into(),
            ));
        }
    }
    if !saw_body || depth != 0 {
        return Err("XHTML chapter has no complete body".into());
    }
    Ok(Chapter {
        title: (!title.value.is_empty()).then_some(title.value),
        elements,
    })
}

fn start_tag(
    tag: &BytesStart<'_>,
    text: &mut Text,
    elements: &mut Vec<DocumentElement>,
    image: &mut impl FnMut(&str) -> Option<PathBuf>,
) -> Result<(), String> {
    let local = tag.local_name();
    match local.as_ref() {
        "img" => {
            text.flush(elements);
            let mut description = String::new();
            let mut source = None;
            for attribute in tag.attributes() {
                let attribute = attribute.map_err(|err| err.to_string())?;
                match attribute.key.as_ref() {
                    "src" => {
                        source = Some(
                            quick_xml::escape::unescape(&attribute.value)
                                .map_err(|err| err.to_string())?
                                .into_owned(),
                        )
                    }
                    "alt" => {
                        description = clean(
                            &quick_xml::escape::unescape(&attribute.value)
                                .map_err(|err| err.to_string())?,
                        )
                    }
                    _ => {}
                }
            }
            elements.push(DocumentElement::Image {
                description,
                width: None,
                height: None,
                relationship_id: None,
                image_path: source.as_deref().and_then(image),
            });
        }
        "br" => text.flush(elements),
        name if is_block(name) => text.flush(elements),
        _ => {}
    }
    Ok(())
}

fn ignored(name: &str) -> bool {
    matches!(
        name,
        "script" | "style" | "svg" | "iframe" | "math" | "object" | "template"
    )
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "aside"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "blockquote"
            | "pre"
            | "li"
            | "dt"
            | "dd"
            | "tr"
            | "th"
            | "td"
            | "figcaption"
            | "hr"
    )
}

fn named_entity(name: &str) -> Option<&'static str> {
    match name {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        "nbsp" => Some(" "),
        "ndash" => Some("–"),
        "mdash" => Some("—"),
        "hellip" => Some("…"),
        "lsquo" => Some("‘"),
        "rsquo" => Some("’"),
        "ldquo" => Some("“"),
        "rdquo" => Some("”"),
        _ => None,
    }
}

pub(super) fn clean(value: &str) -> String {
    let mut text = Text::default();
    text.push(value);
    text.value
}

#[derive(Default)]
struct Text {
    value: String,
    space: bool,
}

impl Text {
    fn push(&mut self, value: &str) {
        for character in value.chars() {
            if character.is_whitespace() {
                self.space = !self.value.is_empty();
            } else if !character.is_control() {
                if mem::take(&mut self.space) {
                    self.value.push(' ');
                }
                self.value.push(character);
            }
        }
    }

    fn flush(&mut self, elements: &mut Vec<DocumentElement>) {
        if !self.value.is_empty() {
            elements.push(DocumentElement::Paragraph {
                runs: vec![FormattedRun {
                    text: mem::take(&mut self.value),
                    formatting: Default::default(),
                }],
            });
        }
        self.space = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn img_src_preserves_literal_tab_and_unescapes_entities() {
        let html =
            br#"<html><body><img src="images/a&#38;b	c.png" alt="A &amp; B"/></body></html>"#;
        let mut seen_src = None;
        let chapter = read(html, 64, |src| {
            seen_src = Some(src.to_string());
            None
        })
        .unwrap();

        assert_eq!(seen_src.as_deref(), Some("images/a&b\tc.png"));
        assert!(matches!(
            chapter.elements.as_slice(),
            [DocumentElement::Image { description, .. }] if description == "A & B"
        ));
    }
}
