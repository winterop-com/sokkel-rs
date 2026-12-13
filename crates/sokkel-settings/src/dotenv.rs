//! A small `.env` parser. It only reads: the process environment is never
//! changed, and `$VAR` is not expanded, so nothing outside the file can
//! affect what it yields.
//!
//! ```text
//! # A comment
//! export APP_PORT=8080          # export is allowed, and so are comments
//! APP_NAME = "my app"           # spaces around = are fine
//! APP_GREETING="line one\nline two"
//! APP_RAW='no $expansion or \escapes'
//! APP_KEY="-----BEGIN KEY-----
//! spans lines in quotes
//! -----END KEY-----"
//! ```

/// One `KEY=value` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) key: String,
    pub(crate) value: String,
    /// The 1-based line the entry starts on.
    pub(crate) line: usize,
}

/// A line that does not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SyntaxError {
    pub(crate) line: usize,
    pub(crate) message: String,
}

/// Parses `.env` text into its entries, in order; later ones repeat earlier
/// keys and should win. Every bad line is reported, not only the first.
pub(crate) fn parse(text: &str) -> Result<Vec<Entry>, Vec<SyntaxError>> {
    let lines: Vec<&str> = text.lines().collect();
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let start = index;
        match entry(&lines, &mut index) {
            Ok(Some((key, value))) => entries.push(Entry {
                key,
                value,
                line: start + 1,
            }),
            Ok(None) => {}
            Err(message) => errors.push(SyntaxError {
                line: start + 1,
                message,
            }),
        }
        index += 1;
    }
    if errors.is_empty() {
        Ok(entries)
    } else {
        Err(errors)
    }
}

/// Parses the entry starting at `lines[*index]`, moving `index` to its last
/// line. `None` for blank lines and comments.
fn entry(lines: &[&str], index: &mut usize) -> Result<Option<(String, String)>, String> {
    let line = lines[*index].trim_start();
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    let line = line
        .strip_prefix("export")
        .filter(|rest| rest.starts_with([' ', '\t']))
        .map_or(line, str::trim_start);
    let Some((key, rest)) = line.split_once('=') else {
        return Err("expected KEY=value".into());
    };
    let key = key.trim();
    if !valid_key(key) {
        return Err(format!(
            "`{key}` is not a variable name: use letters, digits, `_` and `.`, \
             not starting with a digit"
        ));
    }
    let spaced = rest.starts_with([' ', '\t']);
    let rest = rest.trim_start_matches([' ', '\t']);
    let value = match rest.chars().next() {
        Some(quote @ ('"' | '\'')) => quoted(lines, index, &rest[1..], quote)?,
        _ => unquoted(rest, spaced),
    };
    Ok(Some((key.to_owned(), value)))
}

fn valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// An unquoted value ends at a `#` that follows whitespace.
fn unquoted(text: &str, spaced: bool) -> String {
    let mut prev_space = spaced;
    let mut end = text.len();
    for (i, c) in text.char_indices() {
        if c == '#' && prev_space {
            end = i;
            break;
        }
        prev_space = c == ' ' || c == '\t';
    }
    text[..end].trim_end().to_owned()
}

/// A quoted value, which may run over several lines. Double quotes take
/// escapes; single quotes are literal.
fn quoted(lines: &[&str], index: &mut usize, first: &str, quote: char) -> Result<String, String> {
    let mut value = String::new();
    let mut text = first;
    loop {
        let mut chars = text.char_indices();
        while let Some((i, c)) = chars.next() {
            if c == quote {
                let after = text[i + 1..].trim_start();
                if after.is_empty() || after.starts_with('#') {
                    return Ok(value);
                }
                // Not quoted back: it may be the rest of a secret.
                return Err("unexpected text after the closing quote".into());
            }
            if c == '\\' && quote == '"' {
                match chars.next() {
                    Some((_, 'n')) => value.push('\n'),
                    Some((_, 'r')) => value.push('\r'),
                    Some((_, 't')) => value.push('\t'),
                    Some((_, e @ ('"' | '\\' | '$'))) => value.push(e),
                    Some((_, other)) => {
                        value.push('\\');
                        value.push(other);
                    }
                    None => value.push('\\'),
                }
            } else {
                value.push(c);
            }
        }
        *index += 1;
        match lines.get(*index) {
            Some(next) => {
                value.push('\n');
                text = next;
            }
            None => return Err(format!("the value's {quote} quote is never closed")),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn pairs(text: &str) -> Vec<(String, String, usize)> {
        parse(text)
            .unwrap()
            .into_iter()
            .map(|e| (e.key, e.value, e.line))
            .collect()
    }

    fn one(text: &str) -> String {
        pairs(text).remove(0).1
    }

    #[test]
    fn reads_plain_entries_comments_and_export() {
        let text = "# heading\n\nA=1\nexport B = two words  # note\n  C=\nexported=x\n";
        assert_eq!(
            pairs(text),
            vec![
                ("A".into(), "1".into(), 3),
                ("B".into(), "two words".into(), 4),
                ("C".into(), String::new(), 5),
                ("exported".into(), "x".into(), 6),
            ]
        );
    }

    #[test]
    fn a_hash_inside_a_value_is_kept() {
        assert_eq!(one("URL=http://x/#frag"), "http://x/#frag");
        assert_eq!(one("COLOR=#fff"), "#fff");
        assert_eq!(one("EMPTY= # only a comment"), "");
    }

    #[test]
    fn double_quotes_take_escapes() {
        assert_eq!(
            one(r#"A="a\nb\t\"c\" \\ \$HOME \q""#),
            "a\nb\t\"c\" \\ $HOME \\q"
        );
        assert_eq!(one(r#"A="keep # this"  # not this"#), "keep # this");
    }

    #[test]
    fn single_quotes_are_literal() {
        assert_eq!(one(r"A='a\nb $HOME'"), r"a\nb $HOME");
    }

    #[test]
    fn quoted_values_span_lines() {
        let text = "KEY=\"-----BEGIN-----\nabc\n-----END-----\"\nNEXT=1";
        assert_eq!(
            pairs(text),
            vec![
                (
                    "KEY".into(),
                    "-----BEGIN-----\nabc\n-----END-----".into(),
                    1
                ),
                ("NEXT".into(), "1".into(), 4),
            ]
        );
    }

    #[test]
    fn variables_are_not_expanded() {
        assert_eq!(one("A=$PATH"), "$PATH");
        assert_eq!(one("A=\"${PATH}\""), "${PATH}");
    }

    #[test]
    fn reports_every_bad_line_with_its_number() {
        let errors = parse("GOOD=1\nnot an entry\n1BAD=x\nQ=\"open\nR=2").unwrap_err();
        let lines: Vec<usize> = errors.iter().map(|e| e.line).collect();
        assert_eq!(lines, [2, 3, 4]);
        assert!(errors[0].message.contains("KEY=value"));
        assert!(errors[1].message.contains("not a variable name"));
        assert!(errors[2].message.contains("never closed"));
    }

    #[test]
    fn text_after_a_closing_quote_is_an_error() {
        let errors = parse("A=\"x\" y").unwrap_err();
        assert!(errors[0].message.contains("after the closing quote"));
    }
}
