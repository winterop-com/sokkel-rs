//! The parts that a definition and a link have in common: labels, addresses and titles.

use std::ops::Range;

use crate::escape::{escapes, unescape};

/// The maximum number of bytes of a label.
const LONGEST_LABEL: usize = 999;
/// The maximum number of open parentheses in an address.
const MOST_PARENTHESES: usize = 32;

/// A space, a tab or a line end.
pub(crate) fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r')
}

/// The first byte from `at` that is not white space.
pub(crate) fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).copied().is_some_and(is_space) {
        at += 1;
    }
    at
}

/// If there are only spaces and tabs from `at` to the end of the line, the byte after the line.
pub(crate) fn rest_is_blank(bytes: &[u8], mut at: usize) -> Option<usize> {
    while matches!(bytes.get(at), Some(b' ' | b'\t')) {
        at += 1;
    }
    match bytes.get(at) {
        None => Some(at),
        Some(b'\n') => Some(at + 1),
        Some(b'\r') => Some(at + 1 + usize::from(bytes.get(at + 1) == Some(&b'\n'))),
        Some(_) => None,
    }
}

/// The byte after the `]` of a label that starts at `at` with `[`.
pub(crate) fn label(bytes: &[u8], at: usize) -> Option<usize> {
    if bytes.get(at) != Some(&b'[') {
        return None;
    }
    let (mut i, mut has_words) = (at + 1, false);
    while i < bytes.len() && i - at <= LONGEST_LABEL + 1 {
        match bytes[i] {
            b']' => return has_words.then_some(i + 1),
            b'[' => return None,
            _ if escapes(bytes, i) => {
                has_words = true;
                i += 1;
            }
            c => has_words |= !is_space(c),
        }
        i += 1;
    }
    None
}

/// The label of a footnote, `[^label]`, that starts at `at`: the byte after its `]`. It has no
/// white space.
pub(crate) fn footnote_label(bytes: &[u8], at: usize) -> Option<usize> {
    let end = label(bytes, at)?;
    let words = bytes.get(at + 2..end - 1)?;
    let valid = bytes.get(at + 1) == Some(&b'^')
        && !words.is_empty()
        && !words.iter().copied().any(is_space);
    valid.then_some(end)
}

/// The form of a label that is equal for a definition and its references.
pub(crate) fn identifier(label: &str) -> String {
    let words: Vec<&str> = label
        .split([' ', '\t', '\n', '\r'])
        .filter(|word| !word.is_empty())
        .collect();
    let joined = words.join(" ");
    if joined.is_ascii() {
        return joined.to_ascii_lowercase();
    }
    // Two different small letters can have the same capital letter.
    joined.to_lowercase().to_uppercase().to_lowercase()
}

/// The address of a link that starts at `at`, and the byte after it.
pub(crate) fn address(bytes: &[u8], at: usize) -> Option<(Range<usize>, usize)> {
    let mut i = at;
    if bytes.get(at) == Some(&b'<') {
        i += 1;
        while i < bytes.len() {
            match bytes[i] {
                b'>' => return Some((at + 1..i, i + 1)),
                b'<' | b'\n' | b'\r' => return None,
                _ if escapes(bytes, i) => i += 2,
                _ => i += 1,
            }
        }
        return None;
    }
    let mut open = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => {
                open += 1;
                if open > MOST_PARENTHESES {
                    return None;
                }
            }
            b')' if open == 0 => break,
            b')' => open -= 1,
            c if c <= b' ' || c == 127 => break,
            _ if escapes(bytes, i) => i += 1,
            _ => {}
        }
        i += 1;
    }
    (open == 0).then_some((at..i, i))
}

/// The byte after a title, `"..."`, `'...'` or `(...)`, that starts at `at`.
pub(crate) fn title(bytes: &[u8], at: usize) -> Option<usize> {
    let close = match bytes.get(at)? {
        b'(' => b')',
        quote @ (b'"' | b'\'') => *quote,
        _ => return None,
    };
    let mut i = at + 1;
    while i < bytes.len() {
        match bytes[i] {
            c if c == close => return Some(i + 1),
            b'(' if close == b')' => return None,
            _ if escapes(bytes, i) => i += 1,
            _ => {}
        }
        i += 1;
    }
    None
}

/// `[label]: url "title"` at the start of a paragraph.
pub(crate) struct Definition {
    pub label: String,
    pub url: String,
    pub title: Option<String>,
    /// The byte after its last character.
    pub end: usize,
    /// The byte after its last line.
    pub next: usize,
}

/// Reads the definition at the start of `text`.
pub(crate) fn definition(text: &str) -> Option<Definition> {
    let bytes = text.as_bytes();
    let after_label = label(bytes, 0)?;
    if bytes.get(after_label) != Some(&b':') {
        return None;
    }
    let from = skip_space(bytes, after_label + 1);
    let (url, after_url) = address(bytes, from)?;
    if after_url == from {
        return None;
    }
    let at = skip_space(bytes, after_url);
    // A title must be alone at the end of its line. If not, the definition can end before it.
    let titled = (at > after_url)
        .then(|| title(bytes, at))
        .flatten()
        .and_then(|end| Some((end, rest_is_blank(bytes, end)?)));
    let (title, end, next) = match titled {
        Some((end, next)) => (Some(unescape(&text[at + 1..end - 1])), end, next),
        None => (None, after_url, rest_is_blank(bytes, after_url)?),
    };
    Some(Definition {
        label: text[1..after_label - 1].to_owned(),
        url: unescape(&text[url]),
        title,
        end,
        next,
    })
}
