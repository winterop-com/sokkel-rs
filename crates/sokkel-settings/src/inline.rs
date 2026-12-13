//! Lists and maps written inside one string, for environment variables,
//! `.env` entries and secret files, which can only hold text.
//!
//! The syntax is JSON's, loosened: strings may go unquoted, and a map may
//! separate keys from values with `=` as well as `:`. So `[a, b]`,
//! `["a", "b"]`, `{ a = 1, b = 2 }` and `{"a": 1}` all work. A list may also
//! be written without brackets, as `a, b, c`. Every scalar comes out as a
//! string, and is converted to the field's type when deserialized.

use crate::value::{Map, Origin, Value, ValueKind};

/// Parses a list: bracketed, or plain comma-separated.
pub(crate) fn list(text: &str, origin: &Origin) -> Result<Value, String> {
    let trimmed = text.trim();
    if trimmed.starts_with('[') {
        return document(trimmed, origin);
    }
    let items = if trimmed.is_empty() {
        Vec::new()
    } else {
        trimmed
            .split(',')
            .map(|item| Value::string(item.trim(), origin.clone()))
            .collect()
    };
    Ok(Value::new(ValueKind::List(items), origin.clone()))
}

/// Parses a map, which must be in braces.
pub(crate) fn map(text: &str, origin: &Origin) -> Result<Value, String> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        document(trimmed, origin)
    } else {
        Err("expected a map written as { key = value, ... }".into())
    }
}

fn document(text: &str, origin: &Origin) -> Result<Value, String> {
    let mut parser = Parser {
        chars: text.chars().collect(),
        at: 0,
        origin,
    };
    let value = parser.value()?;
    parser.skip_space();
    if parser.at < parser.chars.len() {
        return Err(format!(
            "unexpected `{}` after the value",
            parser.chars[parser.at]
        ));
    }
    Ok(value)
}

struct Parser<'o> {
    chars: Vec<char>,
    at: usize,
    origin: &'o Origin,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.at += 1;
        }
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_space();
        if self.peek() == Some(c) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self) -> Result<Value, String> {
        self.skip_space();
        match self.peek() {
            Some('[') => self.list(),
            Some('{') => self.map(),
            Some('"' | '\'') => Ok(Value::string(self.quoted()?, self.origin.clone())),
            Some(_) => Ok(Value::string(
                self.bare(&[',', ']', '}'])?,
                self.origin.clone(),
            )),
            None => Err("unexpected end of the value".into()),
        }
    }

    fn list(&mut self) -> Result<Value, String> {
        self.at += 1;
        let mut items = Vec::new();
        loop {
            if self.eat(']') {
                break;
            }
            items.push(self.value()?);
            if self.eat(',') {
                continue;
            }
            if self.eat(']') {
                break;
            }
            return Err("expected `,` or `]` in a list".into());
        }
        Ok(Value::new(ValueKind::List(items), self.origin.clone()))
    }

    fn map(&mut self) -> Result<Value, String> {
        self.at += 1;
        let mut map = Map::new();
        loop {
            if self.eat('}') {
                break;
            }
            self.skip_space();
            let key = match self.peek() {
                Some('"' | '\'') => self.quoted()?,
                _ => self.bare(&[':', '=', ',', '}'])?,
            };
            if !(self.eat(':') || self.eat('=')) {
                return Err(format!("expected `=` or `:` after the key `{key}`"));
            }
            let value = self.value()?;
            map.insert(key, value);
            if self.eat(',') {
                continue;
            }
            if self.eat('}') {
                break;
            }
            return Err("expected `,` or `}` in a map".into());
        }
        Ok(Value::new(ValueKind::Map(map), self.origin.clone()))
    }

    /// A run of characters up to a delimiter, trimmed.
    fn bare(&mut self, stops: &[char]) -> Result<String, String> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| !stops.contains(&c) && !matches!(c, '[' | '{'))
        {
            self.at += 1;
        }
        let text: String = self.chars[start..self.at].iter().collect();
        let text = text.trim();
        if text.is_empty() {
            Err("expected a value".into())
        } else {
            Ok(text.to_owned())
        }
    }

    /// A string in double quotes (with JSON escapes) or single quotes (literal).
    fn quoted(&mut self) -> Result<String, String> {
        let quote = self.peek().unwrap_or('"');
        self.at += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err("a quoted string is not closed".into());
            };
            self.at += 1;
            if c == quote {
                return Ok(out);
            }
            if c == '\\' && quote == '"' {
                let Some(escaped) = self.peek() else {
                    return Err("a quoted string is not closed".into());
                };
                self.at += 1;
                out.push(match escaped {
                    '"' => '"',
                    '\\' => '\\',
                    '/' => '/',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => self.unicode()?,
                    other => return Err(format!("`\\{other}` is not an escape")),
                });
            } else {
                out.push(c);
            }
        }
    }

    /// The character of a `\uXXXX` escape, joining a surrogate pair.
    fn unicode(&mut self) -> Result<char, String> {
        let first = self.hex4()?;
        let code = if (0xD800..0xDC00).contains(&first) {
            if self.chars.get(self.at..self.at + 2) != Some(&['\\', 'u']) {
                return Err("a high surrogate must be followed by a low one".into());
            }
            self.at += 2;
            let second = self.hex4()?;
            if !(0xDC00..0xE000).contains(&second) {
                return Err("a high surrogate must be followed by a low one".into());
            }
            0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
        } else {
            first
        };
        char::from_u32(code).ok_or_else(|| format!("`\\u{first:04x}` is not a character"))
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits: String = self
            .chars
            .get(self.at..self.at + 4)
            .ok_or("`\\u` needs four hex digits")?
            .iter()
            .collect();
        let value = u32::from_str_radix(&digits, 16).map_err(|_| "`\\u` needs four hex digits")?;
        self.at += 4;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn render(result: Result<Value, String>) -> String {
        result.unwrap().to_string()
    }

    #[test]
    fn reads_lists_in_every_spelling() {
        let o = &Origin::Default;
        assert_eq!(render(list("a, b ,c", o)), r#"["a", "b", "c"]"#);
        assert_eq!(render(list("[1, 2]", o)), r#"["1", "2"]"#);
        assert_eq!(render(list(r#"["x,y", 'z']"#, o)), r#"["x,y", "z"]"#);
        assert_eq!(render(list("", o)), "[]");
        assert_eq!(render(list("[]", o)), "[]");
        assert_eq!(render(list("[[1, 2], [3]]", o)), r#"[["1", "2"], ["3"]]"#);
    }

    #[test]
    fn reads_maps_with_equals_or_colons() {
        let o = &Origin::Default;
        assert_eq!(
            render(map(r#"{ a = 1, "b c": "two\nlines" }"#, o)),
            r#"{ a = "1", "b c" = "two\nlines" }"#
        );
        assert_eq!(
            render(map("{a: [1, 2], b: {c = d}}", o)),
            r#"{ a = ["1", "2"], b = { c = "d" } }"#
        );
    }

    #[test]
    fn decodes_json_escapes() {
        let o = &Origin::Default;
        assert_eq!(
            render(list(r#"["\u0061", "\b\f\/", "\ud83d\ude00", "\"\\"]"#, o)),
            "[\"a\", \"\\u0008\\u000C/\", \"\u{1F600}\", \"\\\"\\\\\"]"
        );
        assert!(list(r#"["\q"]"#, o).unwrap_err().contains("not an escape"));
        assert!(
            list(r#"["\u00g1"]"#, o)
                .unwrap_err()
                .contains("four hex digits")
        );
        assert!(list(r#"["\ud83d"]"#, o).unwrap_err().contains("surrogate"));
        assert!(
            list(r#"["\udc00"]"#, o)
                .unwrap_err()
                .contains("not a character")
        );
    }

    #[test]
    fn says_what_is_wrong() {
        let o = &Origin::Default;
        assert!(
            list("[1, 2", o)
                .unwrap_err()
                .contains("expected `,` or `]`")
        );
        assert!(map("a = 1", o).unwrap_err().contains("expected a map"));
        assert!(map("{ a 1 }", o).unwrap_err().contains("after the key"));
        assert!(list(r#"["open"#, o).unwrap_err().contains("not closed"));
        assert!(list("[1] x", o).unwrap_err().contains("unexpected `x`"));
    }
}
