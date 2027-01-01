//! Addresses in words with no marks around them: `https://example.org`, `www.example.org` and
//! `me@example.org`.

use std::ops::Range;

use crate::emphasis::{Class, class};
use crate::link::is_space;

/// An address in words.
pub(crate) struct Bare {
    pub place: Range<usize>,
    pub url: String,
}

/// A character of the part before the `@` of an email address.
fn is_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.' | b'_')
}

/// The email addresses that the reader looked at. Without this, a search from each part of a long
/// name would read all of the name.
#[derive(Debug, Default)]
pub(crate) struct Emails {
    /// The end of the last name.
    name_end: usize,
    /// The `@` of a domain that is not valid.
    refused: Option<usize>,
}

/// True if a name can start after this character. After a `_`, it can, because that can be the mark
/// of emphasis.
fn allows_name(before: Option<u8>) -> bool {
    before.is_none_or(|c| c == b'_' || !is_name(c) && c != b'/')
}

/// True if an address can start at `at`. This is a quick test for each character of the words.
pub(crate) fn can_start(bytes: &[u8], at: usize, has_email: bool) -> bool {
    let before = at.checked_sub(1).map(|i| bytes[i]);
    match bytes[at] {
        b'h' | b'H' if starts_with(bytes, at, b"http") => {
            before.is_none_or(|c| !c.is_ascii_alphabetic())
        }
        b'w' | b'W' if starts_with(bytes, at, b"www.") => true,
        c => has_email && is_name(c) && allows_name(before),
    }
}

fn starts_with(bytes: &[u8], at: usize, word: &[u8]) -> bool {
    bytes
        .get(at..at + word.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(word))
}

/// The address that starts at `at`.
pub(crate) fn find(text: &str, at: usize, emails: &mut Emails) -> Option<Bare> {
    let bytes = text.as_bytes();
    let before = text[..at].chars().next_back();
    let scheme = [b"http://".as_slice(), b"https://"]
        .into_iter()
        .find(|scheme| starts_with(bytes, at, scheme))
        .filter(|_| before.is_none_or(|c| !c.is_ascii_alphabetic()));
    if let Some(scheme) = scheme {
        let end = web(text, at + scheme.len())?;
        return Some(Bare {
            place: at..end,
            url: text[at..end].to_owned(),
        });
    }
    if starts_with(bytes, at, b"www.") && class(before) != Class::Word {
        let end = web(text, at).filter(|end| *end > at + 4)?;
        return Some(Bare {
            place: at..end,
            url: format!("http://{}", &text[at..end]),
        });
    }
    let end = email(bytes, at, emails)?;
    Some(Bare {
        place: at..end,
        url: format!("mailto:{}", &text[at..end]),
    })
}

/// The end of a web address whose domain starts at `from`.
fn web(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let domain = text[from..]
        .find(|c: char| !matches!(c, '-' | '_' | '.') && class(Some(c)) != Class::Word)
        .map_or(text.len(), |length| from + length);
    let name = text[from..domain].trim_end_matches(['.', '_', '-']);
    // The last two parts of a domain have no `_`.
    if name.is_empty() || name.rsplit('.').take(2).any(|part| part.contains('_')) {
        return None;
    }
    let mut end = domain;
    while let Some(c) = bytes.get(end) {
        let closes = *c == b']' && matches!(bytes.get(end + 1), Some(b'(' | b'['));
        if is_space(*c) || *c == b'<' || closes {
            break;
        }
        end += 1;
    }
    trimmed(bytes, from, end)
}

/// The address without the punctuation at its end, which is part of the words around it.
fn trimmed(bytes: &[u8], from: usize, mut end: usize) -> Option<usize> {
    let count = |mark| bytes[from..end].iter().filter(|c| **c == mark).count();
    let (open, mut closed) = (count(b'('), count(b')'));
    while end > from {
        match bytes[end - 1] {
            b'!' | b'"' | b'\'' | b'*' | b',' | b'.' | b':' | b'?' | b'_' | b'~' | b']' => {
                end -= 1;
            }
            b')' if closed > open => {
                closed -= 1;
                end -= 1;
            }
            b';' => {
                // A character reference, such as `&amp;`.
                let letters = bytes[from..end - 1]
                    .iter()
                    .rev()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .count();
                let start = end - 1 - letters;
                let named = letters > 0 && start > from && bytes[start - 1] == b'&';
                end = if named { start - 1 } else { end - 1 };
            }
            _ => return Some(end),
        }
    }
    None
}

/// The end of an email address that starts at `at`.
fn email(bytes: &[u8], at: usize, emails: &mut Emails) -> Option<usize> {
    let before = at.checked_sub(1).map(|i| bytes[i]);
    if at >= emails.name_end {
        emails.name_end = at + bytes[at..].iter().take_while(|c| is_name(**c)).count();
    }
    let sign = emails.name_end;
    let refused = emails.refused == Some(sign);
    if !allows_name(before) || sign == at || bytes.get(sign) != Some(&b'@') || refused {
        return None;
    }
    let mut end = sign + 1;
    let mut has_dot = false;
    while let Some(c) = bytes.get(end) {
        match c {
            b'.' if bytes.get(end + 1).is_some_and(u8::is_ascii_alphanumeric) => has_dot = true,
            b'-' | b'_' => {}
            c if c.is_ascii_alphanumeric() => {}
            _ => break,
        }
        end += 1;
    }
    let in_emphasis = before == Some(b'_');
    if in_emphasis {
        // The marks at the end close the emphasis: `_me@example.org_`.
        end -= bytes[..end]
            .iter()
            .rev()
            .take_while(|c| **c == b'_')
            .count();
    }
    if has_dot && bytes[end - 1].is_ascii_alphabetic() {
        return Some(end);
    }
    if in_emphasis {
        emails.refused = Some(sign);
    }
    None
}
