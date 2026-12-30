//! The reader that finds the parts of a text that get a color.
//!
//! It is not a parser. It knows only comments, strings, numbers and words, thus one reader is sufficient for all the
//! languages. If a file has an error or stops in the middle, the reader still gets to the end.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::Range;

use crate::language::{Keys, Language, Quote};

/// What a part of the code is. The program selects a color for it.
///
/// ```
/// use sokkel_highlight::Kind;
///
/// let color = |kind| match kind {
///     Kind::Comment => "gray",
///     Kind::String => "green",
///     _ => "blue",
/// };
/// assert_eq!(color(Kind::Comment), "gray");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A comment with its marks.
    Comment,
    /// A string with its quotes, a character or a regular expression.
    String,
    /// A number, for example `9` or `2.5`.
    Number,
    /// A word of the language, for example `if`.
    Keyword,
    /// A value with a name, for example `true`, or a name in capital letters.
    Constant,
    /// A type, or a section such as `[package]`.
    Type,
    /// A name in front of `(`, or a macro of Rust.
    Function,
    /// A key in a format for data, for example in JSON or YAML.
    Key,
    /// An attribute, a decorator, a lifetime or a line for the preprocessor.
    Attribute,
    /// A variable that starts with `$`.
    Variable,
}

/// A part of the text that gets a color.
///
/// ```
/// use sokkel_highlight::{Kind, Language, Token, tokens};
///
/// let json = Language::named("json").ok_or("no language")?;
/// let first = tokens("[null]", json).into_iter().next();
/// assert_eq!(first, Some(Token { kind: Kind::Constant, range: 1..5 }));
/// # Ok::<(), &str>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    /// What it is.
    pub kind: Kind,
    /// Its bytes in the text.
    pub range: Range<usize>,
}

/// Finds the parts of the text that get a color, in the sequence of the text. The other parts have
/// no token.
///
/// ```
/// use sokkel_highlight::{Kind, Language, tokens};
///
/// let text = "name: moon # near";
/// let yaml = Language::named("yaml").ok_or("no language")?;
/// let kinds: Vec<_> = tokens(text, yaml).iter().map(|token| token.kind).collect();
/// assert_eq!(kinds, [Kind::Key, Kind::Comment]);
/// # Ok::<(), &str>(())
/// ```
pub fn tokens(text: &str, language: &Language) -> Vec<Token> {
    let mut reader = Reader {
        text,
        language,
        at: 0,
        before: None,
        is_line_start: true,
        is_after_keyword: false,
        tokens: Vec::new(),
        line_end: Next::default(),
        brace: Next::default(),
        parenthesis: Next::default(),
        colon: Next::default(),
        not_key: Next::default(),
        brackets: OnceCell::new(),
        regexes: RefCell::default(),
    };
    while reader.at < text.len() {
        reader.step();
    }
    reader.tokens
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// The length of the first part of the text in which each character fits.
fn length(text: &str, fits: impl Fn(char) -> bool) -> usize {
    text.find(|character| !fits(character))
        .unwrap_or(text.len())
}

/// If a key of a data language can have this character.
fn is_in_key(character: char) -> bool {
    is_word(character) || "-./ \"'$@*%()".contains(character)
}

/// The next position of one thing. The reader keeps it until it is past that position, so that it does not read the
/// same part of the text again. The position is the end of the text if the thing does not occur again.
#[derive(Default)]
struct Next(Cell<Option<(usize, usize)>>);

impl Next {
    /// The first position at or after `at`. `find` gives the distance to it from `at`, and is called only if the
    /// position that was kept does not apply.
    fn after(&self, at: usize, text: &str, find: impl FnOnce(&str) -> Option<usize>) -> usize {
        if let Some((from, found)) = self.0.get()
            && (from..=found).contains(&at)
        {
            return found;
        }
        let found = find(&text[at..]).map_or(text.len(), |distance| at + distance);
        self.0.set(Some((at, found)));
        found
    }
}

/// The regular expressions that can start on one line, found in one pass.
#[derive(Default)]
struct Regexes {
    /// The end of that line. Positions after it are not known.
    line_end: usize,
    /// The first and the last `/` of each. The last one on the line is the first here.
    found: Vec<(usize, usize)>,
}

impl Regexes {
    /// Reads the line from its end. At each position it knows where an expression ends that is open there: outside a set
    /// (`[a/b]`) and in one.
    fn of(text: &str, at: usize, line_end: usize) -> Self {
        let mut found = Vec::new();
        let (mut outside, mut outside_later) = (None, None);
        let (mut inside, mut inside_later) = (None, None);
        // the marks are ASCII, so the bytes of other characters are not one of them
        for (index, byte) in text.as_bytes()[at..line_end].iter().enumerate().rev() {
            let index = at + index;
            let (here, here_inside) = match byte {
                b'/' => {
                    if let Some(end) = outside {
                        found.push((index, end));
                    }
                    (Some(index), inside)
                }
                b'\\' => (outside_later, inside_later),
                b'[' => (inside, inside),
                b']' => (outside, outside),
                _ => (outside, inside),
            };
            (outside, outside_later) = (here, outside);
            (inside, inside_later) = (here_inside, inside);
        }
        Self { line_end, found }
    }
}

struct Reader<'a> {
    text: &'a str,
    language: &'a Language,
    at: usize,
    /// The last character that is not a space.
    before: Option<char>,
    /// There are only spaces between the start of the line and this position.
    is_line_start: bool,
    /// There are only spaces between a keyword and this position.
    is_after_keyword: bool,
    tokens: Vec<Token>,
    line_end: Next,
    /// `}`
    brace: Next,
    /// `)`
    parenthesis: Next,
    /// A `:` with a space or nothing after it.
    colon: Next,
    /// A character that a key cannot have.
    not_key: Next,
    /// The `]` of each `[` that starts an attribute of Rust.
    brackets: OnceCell<HashMap<usize, usize>>,
    regexes: RefCell<Regexes>,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn line_end(&self) -> usize {
        self.line_end
            .after(self.at, self.text, |rest| rest.find('\n'))
    }

    /// The part of the line from this position.
    fn line(&self) -> &'a str {
        &self.text[self.at..self.line_end()]
    }

    fn step(&mut self) {
        let rest = self.rest();
        let Some(first) = rest.chars().next() else {
            return;
        };
        if first.is_whitespace() {
            self.is_line_start |= first == '\n';
            self.at += first.len_utf8();
            return;
        }
        let found = self
            .comment(rest)
            .or_else(|| self.line_start())
            .or_else(|| self.rust(rest))
            .or_else(|| self.string(rest))
            .or_else(|| self.regex(rest))
            .or_else(|| self.variable(rest))
            .or_else(|| self.attribute(rest))
            .or_else(|| self.word(rest));
        let (kind, length) = found.unwrap_or((None, first.len_utf8()));
        if let Some(kind) = kind {
            self.tokens.push(Token {
                kind,
                range: self.at..self.at + length,
            });
        }
        self.is_after_keyword = kind == Some(Kind::Keyword);
        // the list mark of YAML can have a key after it
        self.is_line_start &= first == '-' && length == 1 && self.language.keys == Keys::Colon;
        if kind != Some(Kind::Comment) {
            self.before = rest[..length].chars().next_back();
        }
        self.at += length;
    }

    /// The character directly in front of this position. It can be a space.
    fn neighbor(&self) -> Option<char> {
        self.text[..self.at].chars().next_back()
    }

    fn comment(&self, rest: &str) -> Option<(Option<Kind>, usize)> {
        let language = self.language;
        if let Some((start, end)) = language.block_comment
            && rest.starts_with(start)
        {
            let mut depth = 1;
            let mut at = start.len();
            let mut next_end = rest[at..].find(end).map(|next| at + next);
            while depth > 0 {
                let Some(next) = next_end else {
                    at = rest.len();
                    break;
                };
                match rest[at..next]
                    .find(start)
                    .filter(|_| language.has_nested_comments)
                {
                    // the end is after this start, so it stays the next one
                    Some(inner) => (depth, at) = (depth + 1, at + inner + start.len()),
                    None => {
                        (depth, at) = (depth - 1, next + end.len());
                        if depth > 0 {
                            next_end = rest[at..].find(end).map(|next| at + next);
                        }
                    }
                }
            }
            return Some((Some(Kind::Comment), at));
        }
        let mark = language
            .line_comments
            .iter()
            .find(|mark| rest.starts_with(**mark))?;
        // `a#b` in a shell and `a;b` in a value are not comments
        let is_comment = match *mark {
            "#" => self.neighbor().is_none_or(char::is_whitespace),
            ";" => self.is_line_start,
            _ => true,
        };
        is_comment.then(|| (Some(Kind::Comment), self.line().len()))
    }

    /// A key, a section or a line for the preprocessor.
    fn line_start(&self) -> Option<(Option<Kind>, usize)> {
        if !self.is_line_start {
            return None;
        }
        let line = self.line();
        if self.language.has_preprocessor && line.starts_with('#') {
            let space = 1 + length(&line[1..], |character| character == ' ');
            return Some((
                Some(Kind::Attribute),
                space + length(&line[space..], is_word),
            ));
        }
        let is_key = |key: &str| {
            let not_key = || {
                self.not_key.after(self.at, self.text, |rest| {
                    rest.find(|character| !is_in_key(character))
                })
            };
            !key.is_empty() && !key.starts_with("- ") && not_key() >= self.at + key.len()
        };
        match self.language.keys {
            Keys::Colon => {
                let colon = self.colon.after(self.at, self.text, |rest| {
                    rest.match_indices(':').map(|(at, _)| at).find(|at| {
                        let next = rest[at + 1..].chars().next();
                        next.is_none_or(char::is_whitespace)
                    })
                });
                let at = colon - self.at;
                (at < line.len() && is_key(&line[..at])).then_some((Some(Kind::Key), at))
            }
            Keys::Equals if line.starts_with('[') => {
                let end = line.rfind(']')? + 1;
                let after = line[end..].trim_start();
                let is_section = !line[..end].contains([',', '='])
                    && (after.is_empty() || after.starts_with('#'));
                is_section.then_some((Some(Kind::Type), end))
            }
            Keys::Equals => {
                let at = line
                    .find('=')
                    .filter(|at| !line[at + 1..].starts_with('='))?;
                let key = line[..at].trim_end();
                is_key(key).then_some((Some(Kind::Key), key.len()))
            }
            Keys::None | Keys::Strings => None,
        }
    }

    /// The parts that only Rust has.
    fn rust(&self, rest: &str) -> Option<(Option<Kind>, usize)> {
        if !self.language.is_rust {
            return None;
        }
        if rest.starts_with("#[") || rest.starts_with("#![") {
            let brackets = self
                .brackets
                .get_or_init(|| attribute_brackets(self.text, self.at));
            let end = brackets.get(&(self.at + rest.find('[')?))?;
            return Some((Some(Kind::Attribute), end + 1 - self.at));
        }
        if let Some(after) = rest.strip_prefix('\'') {
            let mut characters = after.chars();
            let first = characters.next()?;
            if first == '\\' {
                // the character after the backslash can be the quote
                let skip = 2 + characters.next()?.len_utf8();
                let end = skip + rest[skip..].find(['\'', '\n'])?;
                return rest[end..]
                    .starts_with('\'')
                    .then_some((Some(Kind::String), end + 1));
            }
            if characters.next() == Some('\'') {
                return Some((Some(Kind::String), first.len_utf8() + 2));
            }
            return Some((Some(Kind::Attribute), 1 + length(after, is_word)));
        }
        let prefix = ["br", "cr", "r"]
            .iter()
            .find(|prefix| rest.starts_with(**prefix))?;
        let marks = length(&rest[prefix.len()..], |character| character == '#');
        let start = prefix.len() + marks + 1;
        if !rest[prefix.len() + marks..].starts_with('"') {
            return None;
        }
        let end = format!("\"{}", "#".repeat(marks));
        let length = rest[start..]
            .find(&end)
            .map_or(rest.len(), |at| start + at + end.len());
        Some((Some(Kind::String), length))
    }

    fn string(&self, rest: &str) -> Option<(Option<Kind>, usize)> {
        let quote = self
            .language
            .quotes
            .iter()
            .find(|quote| rest.starts_with(quote.start))?;
        // `do not` is frequently `don't` in the values of these languages
        let is_data = matches!(self.language.keys, Keys::Colon | Keys::Equals);
        if is_data && quote.start == "'" && self.neighbor().is_some_and(is_word) {
            return None;
        }
        let length = string_length(rest, quote);
        let is_key =
            self.language.keys == Keys::Strings && rest[length..].trim_start().starts_with(':');
        Some((Some(if is_key { Kind::Key } else { Kind::String }), length))
    }

    /// A `/` starts a regular expression only where a value can start. In other positions it divides.
    fn regex(&self, rest: &str) -> Option<(Option<Kind>, usize)> {
        let is_value = self
            .before
            .is_none_or(|character| "(,=:[!&|?{};+".contains(character))
            || self.is_after_keyword;
        if !self.language.has_regex || !rest.starts_with('/') || !is_value {
            return None;
        }
        let mut regexes = self.regexes.borrow_mut();
        if self.at >= regexes.line_end {
            *regexes = Regexes::of(self.text, self.at, self.line_end());
        }
        while regexes
            .found
            .pop_if(|(start, _)| *start < self.at)
            .is_some()
        {}
        let (_, end) = regexes
            .found
            .last()
            .filter(|(start, _)| *start == self.at)?;
        let end = end + 1 - self.at;
        Some((Some(Kind::String), end + length(&rest[end..], is_word)))
    }

    fn variable(&self, rest: &str) -> Option<(Option<Kind>, usize)> {
        let after = rest
            .strip_prefix('$')
            .filter(|_| self.language.has_variables)?;
        let close = |next: &Next, mark: char| {
            let end = next.after(self.at, self.text, |rest| rest.find(mark));
            (end < self.line_end()).then_some(end - self.at)
        };
        let end = match after.chars().next()? {
            '{' => close(&self.brace, '}')?,
            '(' if self.language.keys == Keys::Colon => close(&self.parenthesis, ')')?,
            '@' | '#' | '?' | '*' | '!' | '<' | '^' => 1,
            _ => length(after, is_word),
        };
        (end > 0).then_some((Some(Kind::Variable), end + 1))
    }

    /// `@name`, which is a decorator, an annotation or a rule of CSS.
    fn attribute(&self, rest: &str) -> Option<(Option<Kind>, usize)> {
        let after = rest.strip_prefix('@')?;
        let end = length(after, |character| is_word(character) || character == '-');
        let is_attribute = end > 0 && !self.neighbor().is_some_and(is_word);
        is_attribute.then_some((Some(Kind::Attribute), end + 1))
    }

    fn word(&self, rest: &str) -> Option<(Option<Kind>, usize)> {
        let language = self.language;
        let first = rest
            .chars()
            .next()
            .filter(|character| is_word(*character))?;
        if first.is_ascii_digit() {
            let mut end = 0;
            loop {
                end += length(&rest[end..], is_word);
                let mut next = rest[end..].chars();
                if next.next() != Some('.')
                    || !next.next().is_some_and(|next| next.is_ascii_digit())
                {
                    return Some((Some(Kind::Number), end));
                }
                end += 1;
            }
        }
        let end = length(rest, is_word);
        let (word, after) = rest.split_at(end);
        let is_in = |words: &[&str]| {
            words.iter().any(|known| {
                *known == word || (language.ignores_case && known.eq_ignore_ascii_case(word))
            })
        };
        let is_field = self.neighbor() == Some('.');
        if language.is_rust && after.starts_with('!') && !after.starts_with("!=") {
            return Some((Some(Kind::Function), end + 1));
        }
        let kind = if is_in(language.constants) {
            Some(Kind::Constant)
        } else if is_in(language.keywords) && (!is_field || word == "await") {
            Some(Kind::Keyword)
        } else if language.has_types && first.is_uppercase() {
            let is_constant = end > 1 && !word.contains(char::is_lowercase);
            Some(if is_constant {
                Kind::Constant
            } else {
                Kind::Type
            })
        } else if after.starts_with('(') {
            Some(Kind::Function)
        } else {
            None
        };
        Some((kind, end))
    }
}

/// The `]` of each `[` that starts an attribute after `at`, found in one pass. An attribute without an end is not here.
fn attribute_brackets(text: &str, at: usize) -> HashMap<usize, usize> {
    let mut brackets = HashMap::new();
    let mut open = Vec::new();
    for (index, mark) in text[at..].match_indices(['[', ']']) {
        let index = at + index;
        if mark == "[" {
            open.push(index);
        } else if let Some(start) = open.pop()
            && (text[..start].ends_with('#') || text[..start].ends_with("#!"))
        {
            brackets.insert(start, index);
        }
    }
    brackets
}

/// The length of a string with its quotes. If it has no end, it stops at the end of the line or of the text.
fn string_length(text: &str, quote: &Quote) -> usize {
    let mut at = quote.start.len();
    while let Some(character) = text[at..].chars().next() {
        if text[at..].starts_with(quote.end) {
            return at + quote.end.len();
        }
        if character == '\n' && !quote.has_lines {
            break;
        }
        at += character.len_utf8();
        if character == '\\' && quote.has_escapes {
            let next = text[at..]
                .chars()
                .next()
                .filter(|next| *next != '\n' || quote.has_lines);
            at += next.map_or(0, char::len_utf8);
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::Kind::*;
    use super::*;

    fn found<'a>(file: &str, text: &'a str) -> Vec<(Kind, &'a str)> {
        let language = Language::find(file, text).expect("the language");
        tokens(text, language)
            .into_iter()
            .map(|token| (token.kind, &text[token.range]))
            .collect()
    }

    #[test]
    fn rust() {
        assert_eq!(
            found(
                "a.rs",
                "#[test]\nfn a<'b>() -> Vec<u8> { vec![b'\\'', 0..9] } // x"
            ),
            [
                (Attribute, "#[test]"),
                (Keyword, "fn"),
                (Attribute, "'b"),
                (Type, "Vec"),
                (Function, "vec!"),
                (String, "'\\''"),
                (Number, "0"),
                (Number, "9"),
                (Comment, "// x"),
            ]
        );
        assert_eq!(
            found("a.rs", "r#\"a \" b\"# /* a /* b */ c */ 'x'"),
            [
                (String, "r#\"a \" b\"#"),
                (Comment, "/* a /* b */ c */"),
                (String, "'x'"),
            ]
        );
    }

    #[test]
    fn typescript() {
        assert_eq!(
            found("a.ts", "const a = b / c / 2; x(/[/\"]+/g)"),
            [
                (Keyword, "const"),
                (Number, "2"),
                (Function, "x"),
                (String, "/[/\"]+/g"),
            ]
        );
        assert_eq!(
            found("a.ts", "`a\n${b}` // c"),
            [(String, "`a\n${b}`"), (Comment, "// c")]
        );
    }

    #[test]
    fn python() {
        assert_eq!(
            found(
                "a.py",
                "@cache\ndef a():\n  \"\"\"b\n'c\"\"\"\n  return None"
            ),
            [
                (Attribute, "@cache"),
                (Keyword, "def"),
                (Function, "a"),
                (String, "\"\"\"b\n'c\"\"\""),
                (Keyword, "return"),
                (Constant, "None"),
            ]
        );
    }

    #[test]
    fn data() {
        assert_eq!(
            found("a.yaml", "a: don't # c\n- b-c: 'd'\nurl: http://x#y"),
            [
                (Key, "a"),
                (Comment, "# c"),
                (Key, "b-c"),
                (String, "'d'"),
                (Key, "url"),
            ]
        );
        assert_eq!(
            found("a.toml", "[a.b] # c\nd-e = [1, 2.5]\n\"f\" = true"),
            [
                (Type, "[a.b]"),
                (Comment, "# c"),
                (Key, "d-e"),
                (Number, "1"),
                (Number, "2.5"),
                (Key, "\"f\""),
                (Constant, "true"),
            ]
        );
        assert_eq!(
            found("a.json", r#"{"a\"": "b", "c" : null}"#),
            [
                (Key, r#""a\"""#),
                (String, "\"b\""),
                (Key, "\"c\""),
                (Constant, "null"),
            ]
        );
    }

    #[test]
    fn shell_and_sql() {
        assert_eq!(
            found("a.sh", "if [ $# -gt 1 ]; then a=${b#c} # d"),
            [
                (Keyword, "if"),
                (Variable, "$#"),
                (Number, "1"),
                (Keyword, "then"),
                (Variable, "${b#c}"),
                (Comment, "# d"),
            ]
        );
        assert_eq!(
            found("a.sql", "SELECT count(*) from t -- x"),
            [
                (Keyword, "SELECT"),
                (Function, "count"),
                (Keyword, "from"),
                (Comment, "-- x"),
            ]
        );
    }

    /// The reader must not read the same part of a text again and again. With these sizes, such a reader needs many
    /// minutes and this one about a second, so the limit is safe on a slow computer.
    #[test]
    fn the_time_grows_with_the_length_of_the_text() {
        const COUNT: usize = 600_000;
        let many = |piece: &str| piece.repeat(COUNT);
        let texts = [
            ("a.rs", many("#[")),
            ("a.rs", many("#[") + "]"),
            ("a.rs", many("#![")),
            ("a.rs", many("/* ")),
            ("a.rs", many("/* ") + "*/"),
            ("a.rs", many("'\\a' ")),
            ("a.js", many("=/[")),
            ("a.js", many("=/[") + "\n" + &many("=/[") + "/"),
            ("a.js", many("=/\\")),
            ("a.js", many("return") + &many(" ") + &many("./")),
            ("a.js", "return".to_owned() + &many(" ") + &many("./")),
            ("a.sh", many("${")),
            ("a.sh", many("${a}")),
            ("a.scss", many("$(")),
            ("a.yaml", many("- ")),
            ("a.yaml", many("- ") + "a: b"),
            ("a.yaml", many("-")),
            ("a.yaml", many("-") + "|: a"),
            ("a.toml", many("[")),
            ("a.json", many("\"\"") + &many(" ")),
        ];
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut open: Vec<usize> = (0..texts.len()).collect();
        for (index, (file, text)) in texts.into_iter().enumerate() {
            let sender = sender.clone();
            std::thread::spawn(move || {
                let language = Language::find(file, &text).expect("the language");
                let count = tokens(&text, language).len();
                sender.send((index, count)).ok();
            });
        }
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !open.is_empty() {
            let left = limit.saturating_duration_since(std::time::Instant::now());
            let Ok((index, _)) = receiver.recv_timeout(left) else {
                panic!("the texts with these numbers take too long: {open:?}");
            };
            open.retain(|other| *other != index);
        }
    }

    /// Each language gets text that has no end for its strings and comments, and characters of more than one byte.
    #[test]
    fn the_reader_always_gets_to_the_end() {
        let pieces = [
            "\"",
            "'",
            "`",
            "\\",
            "/*",
            "*/",
            "//",
            "#",
            "#[",
            "[",
            "]",
            "$",
            "${",
            "@",
            "r#\"",
            "\u{e5}",
            "\u{1f600}",
            "'\\",
            "\n",
            " ",
            "a",
            "9.",
            ":",
            "=",
            "--[[",
            "/",
            "- ",
            "!",
            "\r\n",
        ];
        for language in crate::language::LANGUAGES {
            for a in pieces {
                for b in pieces {
                    for c in pieces {
                        let text = format!("{a}{b}{c}");
                        let mut end = 0;
                        for token in tokens(&text, language) {
                            assert!(
                                token.range.start >= end && !token.range.is_empty(),
                                "{} {text:?}",
                                language.name
                            );
                            end = token.range.end;
                            assert!(
                                text.get(token.range).is_some(),
                                "{} {text:?}",
                                language.name
                            );
                        }
                    }
                }
            }
        }
    }
}
