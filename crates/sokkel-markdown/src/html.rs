//! HTML: the blocks that start with it, and the tags in words.

use crate::link::{is_space, rest_is_blank, skip_space};

/// The tags that start a block of HTML, also in the middle of a paragraph.
const BLOCKS: [&str; 62] = [
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

/// The tags with text that is not HTML.
const RAW: [&str; 4] = ["script", "pre", "style", "textarea"];

/// Where a block of HTML ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    /// At the line with the end tag of one of [`RAW`].
    Raw,
    /// At the line with this text.
    Text(&'static str),
    /// Before a blank line.
    Blank,
}

impl End {
    /// True if `line` is the last line of the block.
    pub fn is_in(self, line: &str) -> bool {
        match self {
            End::Blank => false,
            End::Text(end) => line.contains(end),
            End::Raw => line.match_indices("</").any(|(at, _)| {
                let after = &line.as_bytes()[at + 2..];
                RAW.iter().any(|name| {
                    after.get(name.len()) == Some(&b'>')
                        && after[..name.len()].eq_ignore_ascii_case(name.as_bytes())
                })
            }),
        }
    }
}

/// If `line` starts a block of HTML, where that block ends. `in_words` is true if the line can
/// also continue a paragraph.
pub(crate) fn block(line: &str, in_words: bool) -> Option<End> {
    let bytes = line.as_bytes();
    let after = bytes.strip_prefix(b"<")?;
    if after.starts_with(b"!--") {
        return Some(End::Text("-->"));
    }
    if after.starts_with(b"?") {
        return Some(End::Text("?>"));
    }
    if after.starts_with(b"![CDATA[") {
        return Some(End::Text("]]>"));
    }
    if let [b'!', letter, ..] = after
        && letter.is_ascii_alphabetic()
    {
        return Some(End::Text(">"));
    }
    let closes = after.starts_with(b"/");
    let after = &after[usize::from(closes)..];
    let length = after
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric())
        .count();
    let (name, after) = after.split_at(length);
    let ends = matches!(after.first(), None | Some(b' ' | b'\t' | b'>'));
    let is_one_of = |names: &[&str]| {
        names
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known.as_bytes()))
    };
    if !closes && ends && is_one_of(&RAW) {
        return Some(End::Raw);
    }
    if (ends || after.starts_with(b"/>")) && is_one_of(&BLOCKS) {
        return Some(End::Blank);
    }
    let alone = !in_words && tag(bytes, 0).is_some_and(|end| rest_is_blank(bytes, end).is_some());
    alone.then_some(End::Blank)
}

/// The byte after the tag that starts at the `<` at `at`.
pub(crate) fn tag(bytes: &[u8], at: usize) -> Option<usize> {
    let closes = bytes.get(at + 1) == Some(&b'/');
    let mut i = at + 1 + usize::from(closes);
    if !bytes.get(i)?.is_ascii_alphabetic() {
        return None;
    }
    while bytes
        .get(i)
        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-')
    {
        i += 1;
    }
    if closes {
        i = skip_space(bytes, i);
        return (bytes.get(i) == Some(&b'>')).then_some(i + 1);
    }
    loop {
        let next = skip_space(bytes, i);
        match bytes.get(next)? {
            b'>' => return Some(next + 1),
            b'/' => return (bytes.get(next + 1) == Some(&b'>')).then_some(next + 2),
            c if next > i && (c.is_ascii_alphabetic() || matches!(c, b'_' | b':')) => {}
            _ => return None,
        }
        i = attribute(bytes, next)?;
    }
}

/// The byte after the attribute that starts at `at`.
fn attribute(bytes: &[u8], mut at: usize) -> Option<usize> {
    while bytes
        .get(at)
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b':' | b'.' | b'-'))
    {
        at += 1;
    }
    let equals = skip_space(bytes, at);
    if bytes.get(equals) != Some(&b'=') {
        return Some(at);
    }
    let value = skip_space(bytes, equals + 1);
    let quote = *bytes.get(value)?;
    if matches!(quote, b'"' | b'\'') {
        let length = bytes[value + 1..].iter().position(|c| *c == quote)?;
        return Some(value + length + 2);
    }
    let length = bytes[value..]
        .iter()
        .take_while(|c| !is_space(**c) && !matches!(c, b'"' | b'\'' | b'=' | b'<' | b'>' | b'`'))
        .count();
    (length > 0).then_some(value + length)
}
