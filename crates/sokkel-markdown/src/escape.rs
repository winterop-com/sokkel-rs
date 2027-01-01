//! Escapes (`\*`) and character references (`&amp;`).

use std::collections::HashMap;
use std::sync::OnceLock;

/// The longest name of a character, `CounterClockwiseContourIntegral`, has 31 letters.
const LONGEST_NAME: usize = 31;

/// The name of each character, such as `&amp;`, with its characters.
fn names() -> &'static HashMap<&'static str, &'static str> {
    static NAMES: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        entities::ENTITIES
            .iter()
            .filter(|entity| entity.entity.ends_with(';'))
            .map(|entity| (entity.entity, entity.characters))
            .collect()
    })
}

/// The character of a number. A number that no text can have gives the replacement character.
fn numbered(number: u32) -> char {
    let refused = matches!(number, 0..=8 | 11 | 14..=31 | 127..=159 | 0xfdd0..=0xfdef)
        || number & 0xfffe == 0xfffe;
    char::from_u32(number)
        .filter(|_| !refused)
        .unwrap_or(char::REPLACEMENT_CHARACTER)
}

/// The character reference that starts at the `&` at `at`: its characters, and the byte after it.
pub(crate) fn reference(text: &str, at: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let limit = bytes.len().min(at + LONGEST_NAME + 2);
    let end = (at + 1..limit).find(|&i| bytes[i] == b';')?;
    let name = &bytes[at + 1..end];
    if let [b'#', digits @ ..] = name {
        let (digits, base, most) = match digits {
            [b'x' | b'X', hex @ ..] => (hex, 16, 6),
            _ => (digits, 10, 7),
        };
        let valid = (1..=most).contains(&digits.len())
            && digits.iter().all(|c| char::from(*c).is_digit(base));
        let digits = std::str::from_utf8(digits).ok().filter(|_| valid)?;
        let number = u32::from_str_radix(digits, base).ok()?;
        return Some((numbered(number).to_string(), end + 1));
    }
    if !name.iter().all(u8::is_ascii_alphanumeric) {
        return None;
    }
    let characters = names().get(text.get(at..=end)?)?;
    Some(((*characters).to_owned(), end + 1))
}

/// True if a `\` at `at` removes the meaning of the character after it.
pub(crate) fn escapes(bytes: &[u8], at: usize) -> bool {
    bytes[at] == b'\\' && bytes.get(at + 1).is_some_and(u8::is_ascii_punctuation)
}

/// The text with each escape and each character reference replaced by its character.
pub(crate) fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut from, mut at) = (0, 0);
    while at < bytes.len() {
        if escapes(bytes, at) {
            out.push_str(&text[from..at]);
            from = at + 1;
            at += 2;
        } else if bytes[at] == b'&'
            && let Some((characters, end)) = reference(text, at)
        {
            out.push_str(&text[from..at]);
            out.push_str(&characters);
            (from, at) = (end, end);
        } else {
            at += 1;
        }
    }
    out.push_str(&text[from..]);
    visible(out)
}

/// The text with the replacement character for U+0000, as CommonMark tells for safety.
pub(crate) fn visible(text: String) -> String {
    if text.contains('\0') {
        text.replace('\0', "\u{fffd}")
    } else {
        text
    }
}
