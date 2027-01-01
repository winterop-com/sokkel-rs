//! The blocks of a text: paragraphs, lists, quotes, code and tables.
//!
//! The reader takes one line at a time. First it finds the open blocks that the line continues.
//! Then it finds the blocks that start in the line. The remaining words go into the last block.
//! This is the method of the CommonMark specification.

use std::collections::HashSet;
use std::ops::Range;

use crate::escape::{unescape, visible};
use crate::inline::Words;
use crate::link::{footnote_label, identifier, is_space, rest_is_blank};
use crate::node::{Align, Format, Kind, Node};
use crate::source::{Content, Lines};
use crate::{Options, TooDeep, html, link, table};

/// A tab goes to the next column that this number divides.
const TAB: usize = 4;
/// A line with this indent is code, and not the start of another block.
const CODE_INDENT: usize = 4;
/// The maximum number of digits of an item in a list.
const MOST_DIGITS: usize = 9;

/// The labels that have a definition.
#[derive(Debug, Default)]
pub(crate) struct Labels {
    pub links: HashSet<String>,
    pub footnotes: HashSet<String>,
}

/// What an open block is, with the data that its next lines need.
#[derive(Debug, Clone, PartialEq)]
enum Block<'a> {
    Root,
    Quote,
    List {
        /// The character of the marker: `-`, `+`, `*`, `.` or `)`.
        marker: u8,
        start: Option<u64>,
    },
    Item {
        /// The indent of the lines that continue the item.
        indent: usize,
    },
    Footnote {
        label: &'a str,
    },
    Paragraph,
    Heading {
        depth: u8,
    },
    Rule,
    IndentedCode,
    /// Code between two fences, or math between two `$$`.
    Fenced {
        fence: u8,
        length: usize,
        indent: usize,
        info: &'a str,
    },
    Html(html::End),
    Table {
        align: Vec<Align>,
        /// Each row, with its first byte in the text.
        rows: Vec<(usize, &'a str)>,
    },
    Definition {
        label: String,
        url: String,
        title: Option<String>,
    },
}

/// A block, in the list of all blocks.
#[derive(Debug)]
struct Entry<'a> {
    block: Block<'a>,
    parent: usize,
    depth: usize,
    children: Vec<usize>,
    content: Content,
    /// The bytes of the block in the text.
    place: Range<usize>,
    /// Its first and its last line.
    lines: (usize, usize),
}

/// The line that the reader takes, and how far it is.
#[derive(Debug, Default, Clone, Copy)]
struct Line<'a> {
    text: &'a str,
    /// The line end: `\n`, `\r\n`, `\r` or nothing.
    end: &'a str,
    /// The first byte of the line in the text.
    from: usize,
    number: usize,
    /// The next byte to read, and its column.
    at: usize,
    column: usize,
    /// True if the reader used only a part of the tab at `at`.
    in_tab: bool,
    /// The next byte that is not white space, and the number of columns to it.
    next: usize,
    indent: usize,
}

impl<'a> Line<'a> {
    fn bytes(&self) -> &'a [u8] {
        self.text.as_bytes()
    }

    /// The bytes from the next one that is not white space.
    fn rest(&self) -> &'a [u8] {
        &self.bytes()[self.next..]
    }

    fn is_blank(&self) -> bool {
        self.next == self.text.len()
    }

    /// Finds the next byte that is not white space.
    fn look(&mut self) {
        let mut column = self.column;
        self.next = self.at;
        while let Some(c) = self.bytes().get(self.next) {
            match c {
                b' ' => column += 1,
                b'\t' => column += TAB - column % TAB,
                _ => break,
            }
            self.next += 1;
        }
        self.indent = column - self.column;
    }

    /// Goes past this number of columns.
    fn skip_columns(&mut self, mut count: usize) {
        while count > 0
            && let Some(c) = self.bytes().get(self.at)
        {
            let width = if *c == b'\t' {
                TAB - self.column % TAB
            } else {
                1
            };
            self.in_tab = width > count;
            self.column += width.min(count);
            if !self.in_tab {
                self.at += 1;
            }
            count -= width.min(count);
        }
        self.look();
    }

    /// Goes to the next byte that is not white space, and then past `count` bytes.
    fn skip_marker(&mut self, count: usize) {
        self.skip_columns(self.indent);
        self.skip_columns(count);
    }

    /// Goes past one space after a marker.
    fn skip_space(&mut self) {
        if matches!(self.bytes().get(self.at), Some(b' ' | b'\t')) {
            self.skip_columns(1);
        }
    }

    fn finish(&mut self) {
        self.at = self.text.len();
        self.in_tab = false;
        self.look();
    }

    fn end_of_text(&self) -> usize {
        self.from + self.text.len()
    }
}

/// What the start of a block does with the remaining words of the line.
enum Started {
    /// Other blocks can start in the block.
    Container(usize),
    /// The words go into the block.
    Leaf(usize),
}

pub(crate) struct Reader<'a> {
    text: &'a str,
    options: &'a Options,
    entries: Vec<Entry<'a>>,
    /// The last open block.
    tip: usize,
    line: Line<'a>,
    lines: Lines,
    labels: Labels,
    too_deep: bool,
}

/// The number of bytes that are equal to the first.
fn run(bytes: &[u8]) -> usize {
    bytes
        .first()
        .map_or(0, |c| bytes.iter().take_while(|other| *other == c).count())
}

/// True for `---`, `* * *` and lines such as these.
fn is_rule(bytes: &[u8]) -> bool {
    let Some(mark @ (b'*' | b'-' | b'_')) = bytes.first() else {
        return false;
    };
    let mut count = 0;
    for c in bytes {
        if c == mark {
            count += 1;
        } else if !matches!(c, b' ' | b'\t') {
            return false;
        }
    }
    count >= 3
}

/// The text without its last line end.
fn without_end(text: &str) -> &str {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix(['\n', '\r']))
        .unwrap_or(text)
}

/// The lines without the blank ones at the end.
fn without_blank_end(mut text: &str) -> &str {
    loop {
        let line = without_end(text);
        let from = line.rfind(['\n', '\r']).map_or(0, |at| at + 1);
        if from == 0 || line[from..].contains(|c| c != ' ' && c != '\t') {
            return line;
        }
        text = &text[..from];
    }
}

/// The text with each escape replaced, or `None` if it is empty.
fn words_or_none(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| unescape(text))
}

/// The next line from `from`: its text and its line end.
fn line_at(text: &str, from: usize) -> (&str, &str) {
    let rest = &text[from..];
    let length = rest.find(['\n', '\r']).unwrap_or(rest.len());
    let end = match rest.as_bytes()[length..] {
        [b'\r', b'\n', ..] => 2,
        [_, ..] => 1,
        [] => 0,
    };
    (&rest[..length], &rest[length..length + end])
}

/// The properties at the top: the node, and the byte after them.
fn frontmatter(text: &str, from: usize) -> Option<(Node, usize, usize)> {
    let (first, end) = line_at(text, from);
    let fence = first.trim_end_matches([' ', '\t']);
    let format = match fence {
        "---" => Format::Yaml,
        "+++" => Format::Toml,
        _ => return None,
    };
    let start = from + first.len() + end.len();
    let (mut at, mut lines) = (start, 1);
    while at < text.len() {
        let (line, end) = line_at(text, at);
        lines += 1;
        if line.trim_end_matches([' ', '\t']) == fence {
            let value = without_end(&text[start..at]).to_owned();
            let after = at + line.len();
            let node = Node::new(Kind::Frontmatter { format, value }, from, after, Vec::new());
            return Some((node, after + end.len(), lines));
        }
        at += line.len() + end.len();
    }
    None
}

impl<'a> Reader<'a> {
    pub fn new(text: &'a str, options: &'a Options) -> Self {
        let root = Entry {
            block: Block::Root,
            parent: 0,
            depth: 1,
            children: Vec::new(),
            content: Content::default(),
            place: 0..text.len(),
            lines: (1, 1),
        };
        Reader {
            text,
            options,
            entries: vec![root],
            tip: 0,
            line: Line::default(),
            lines: Lines(vec![0]),
            labels: Labels::default(),
            too_deep: false,
        }
    }

    pub fn read(mut self) -> Result<Node, TooDeep> {
        // An editor can write a byte order mark. It is not part of the words.
        let mut from = self.text.len() - self.text.trim_start_matches('\u{feff}').len();
        let properties = self
            .options
            .frontmatter
            .then(|| frontmatter(self.text, from))
            .flatten();
        let mut number = 0;
        if let Some((_, after, lines)) = &properties {
            let mut at = from;
            while at < *after {
                let (line, end) = line_at(self.text, at);
                at += line.len() + end.len();
                if !end.is_empty() {
                    self.lines.0.push(at);
                }
            }
            (from, number) = (*after, *lines);
        }
        while from < self.text.len() && !self.too_deep {
            let (text, end) = line_at(self.text, from);
            number += 1;
            self.line = Line {
                text,
                end,
                from,
                number,
                ..Line::default()
            };
            self.line.look();
            self.take_line();
            from += text.len() + end.len();
            if !end.is_empty() {
                self.lines.0.push(from);
            }
        }
        let tip = &mut self.entries[self.tip];
        if matches!(tip.block, Block::Html(end) if end != html::End::Blank)
            && self.text.ends_with(['\n', '\r'])
        {
            // HTML with no end goes to the end of the text, also past the last line end.
            tip.content.push("\n", self.text.len());
            tip.place.end = self.text.len();
        }
        while self.tip != 0 && !self.too_deep {
            self.close_tip();
        }
        if self.too_deep {
            return Err(TooDeep);
        }
        self.extend_parents();
        let mut root = self.node(0);
        if self.too_deep {
            return Err(TooDeep);
        }
        if let Some((node, ..)) = properties {
            root.children.insert(0, node);
        }
        self.lines.complete(&mut root);
        Ok(root)
    }

    fn take_line(&mut self) {
        let Some((mut at, all)) = self.continued() else {
            return;
        };
        // The line can have words that continue a paragraph in a block that it does not continue.
        let mut lazy = !all && self.entries[self.tip].block == Block::Paragraph;
        while !self.line.is_blank() && self.takes_blocks(at) {
            let Some(started) = self.start(at, lazy) else {
                break;
            };
            lazy = false;
            match started {
                Started::Container(id) => at = id,
                Started::Leaf(id) => {
                    at = id;
                    break;
                }
            }
            if self.too_deep {
                return;
            }
        }
        if lazy && !self.line.is_blank() {
            self.add_line(self.tip);
            return;
        }
        while self.tip != at {
            self.close_tip();
        }
        self.add_words(at);
    }

    /// The last open block that the line continues, and if it continues all open blocks. `None` if
    /// the line closes a fence, and has no words for another block.
    fn continued(&mut self) -> Option<(usize, bool)> {
        let mut open = Vec::new();
        let mut id = self.tip;
        while id != 0 {
            open.push(id);
            id = self.entries[id].parent;
        }
        let mut at = 0;
        for id in open.into_iter().rev() {
            if self.closes_fence(id) {
                self.entries[id].place.end = self.line.end_of_text();
                self.entries[id].lines.1 = self.line.number;
                self.close_tip();
                return None;
            }
            if !self.continues(id) {
                return Some((at, false));
            }
            at = id;
        }
        Some((at, true))
    }

    fn closes_fence(&self, id: usize) -> bool {
        let Block::Fenced { fence, length, .. } = self.entries[id].block else {
            return false;
        };
        let rest = self.line.rest();
        let count = run(rest);
        self.line.indent < CODE_INDENT
            && rest.first() == Some(&fence)
            && count >= length
            && rest_is_blank(rest, count).is_some()
    }

    /// Tells if the line continues an open block, and goes past the marks of that block.
    fn continues(&mut self, id: usize) -> bool {
        let line = &mut self.line;
        let blank = line.is_blank();
        match &self.entries[id].block {
            Block::Root | Block::List { .. } => true,
            Block::Quote => {
                let marked = line.indent < CODE_INDENT && line.rest().first() == Some(&b'>');
                if marked {
                    line.skip_marker(1);
                    let words = if line.is_blank() {
                        line.text.len()
                    } else {
                        line.at
                    };
                    self.entries[id].place.end = line.from + words;
                    self.entries[id].lines.1 = line.number;
                    line.skip_space();
                }
                marked
            }
            Block::Item { indent } => {
                let inside = line.indent >= *indent;
                if blank {
                    line.skip_columns((*indent).min(line.indent));
                    return !self.entries[id].children.is_empty();
                }
                if inside {
                    line.skip_columns(*indent);
                }
                inside
            }
            Block::Footnote { .. } => {
                let inside = blank || line.indent >= CODE_INDENT;
                if inside {
                    line.skip_columns(CODE_INDENT.min(line.indent));
                }
                inside
            }
            Block::IndentedCode => {
                let inside = blank || line.indent >= CODE_INDENT;
                if inside {
                    line.skip_columns(CODE_INDENT.min(line.indent));
                }
                inside
            }
            Block::Fenced { indent, .. } => {
                line.skip_columns((*indent).min(line.indent));
                true
            }
            Block::Html(end) => *end != html::End::Blank || !blank,
            Block::Paragraph | Block::Table { .. } => !blank,
            Block::Heading { .. } | Block::Rule | Block::Definition { .. } => false,
        }
    }

    /// True if another block can start in this one, or in its place.
    fn takes_blocks(&self, id: usize) -> bool {
        !matches!(
            self.entries[id].block,
            Block::IndentedCode | Block::Fenced { .. } | Block::Html(_)
        )
    }

    /// Starts a block in the block `at`, or after it. `lazy` is true if the line can also continue
    /// a paragraph in a block that it does not continue.
    fn start(&mut self, at: usize, lazy: bool) -> Option<Started> {
        let line = self.line;
        let rest = line.rest();
        let in_words = lazy || self.entries[at].block == Block::Paragraph;
        if line.indent >= CODE_INDENT {
            if in_words || matches!(self.entries[at].block, Block::Table { .. }) {
                return None;
            }
            let start = line.from + line.at;
            self.line.skip_columns(CODE_INDENT);
            let id = self.open(at, Block::IndentedCode);
            self.entries[id].place.start = start;
            return Some(Started::Leaf(id));
        }
        let started = match rest.first()? {
            b'>' => Some(self.start_quote(at)),
            b'#' => self.start_heading(at),
            b'`' | b'~' | b'$' => self.start_fenced(at),
            b'<' => html::block(&line.text[line.next..], in_words).map(|end| {
                let id = self.open(at, Block::Html(end));
                self.entries[id].place.start = line.from + line.at;
                Started::Leaf(id)
            }),
            b'[' => self.start_footnote(at),
            _ => None,
        };
        started
            .or_else(|| self.underline(at))
            .or_else(|| is_rule(rest).then(|| self.start_line(at, Block::Rule)))
            .or_else(|| self.start_item(at))
            .or_else(|| self.start_table(at))
    }

    /// Opens a block that has only this line.
    fn start_line(&mut self, at: usize, block: Block<'a>) -> Started {
        let id = self.open(at, block);
        self.entries[id].place.end = self.line.end_of_text();
        self.line.finish();
        Started::Leaf(id)
    }

    fn start_quote(&mut self, at: usize) -> Started {
        let id = self.open(at, Block::Quote);
        self.line.skip_marker(1);
        self.line.skip_space();
        Started::Container(id)
    }

    /// `# Words #`
    fn start_heading(&mut self, at: usize) -> Option<Started> {
        let depth = run(self.line.rest());
        let after = self.line.next + depth;
        let depth = u8::try_from(depth).ok().filter(|depth| *depth <= 6)?;
        let line = self.line;
        if !matches!(line.bytes().get(after), None | Some(b' ' | b'\t')) {
            return None;
        }
        let blank = [' ', '\t'];
        let words = line.text[after..].trim_matches(blank);
        let start = line.text.len() - line.text[after..].trim_start_matches(blank).len();
        let open = words.trim_end_matches('#');
        // A run of `#` at the end is not part of the words, if white space is before it.
        let words = if open.is_empty() || open.ends_with(blank) {
            open.trim_end_matches(blank)
        } else {
            words
        };
        let started = self.start_line(at, Block::Heading { depth });
        self.entries[self.tip]
            .content
            .push(words, line.from + start);
        Some(started)
    }

    /// The first fence of code or of math.
    fn start_fenced(&mut self, at: usize) -> Option<Started> {
        let line = self.line;
        let length = run(line.rest());
        let fence = *line.rest().first()?;
        let (least, allowed) = match fence {
            b'$' => (2, self.options.math),
            _ => (3, true),
        };
        let info = &line.text[line.next + length..];
        if !allowed || length < least || fence != b'~' && info.contains(char::from(fence)) {
            return None;
        }
        let block = Block::Fenced {
            fence,
            length,
            indent: line.indent,
            info: info.trim_start_matches([' ', '\t']),
        };
        let id = self.open(at, block);
        self.line.finish();
        Some(Started::Leaf(id))
    }

    /// `[^label]: `
    fn start_footnote(&mut self, at: usize) -> Option<Started> {
        let rest = self.line.rest();
        let end = footnote_label(rest, 0)?;
        if rest.get(end) != Some(&b':') {
            return None;
        }
        let line = self.line;
        let label = &line.text[line.next + 2..line.next + end - 1];
        self.labels.footnotes.insert(identifier(label));
        let id = self.open(at, Block::Footnote { label });
        self.line.skip_marker(end + 1);
        self.line.skip_columns(self.line.indent);
        Some(Started::Container(id))
    }

    /// A line of `=` or `-` below words makes them a heading.
    fn underline(&mut self, at: usize) -> Option<Started> {
        let rest = self.line.rest();
        let depth = match rest.first()? {
            b'=' => 1,
            b'-' => 2,
            _ => return None,
        };
        if self.entries[at].block != Block::Paragraph || rest_is_blank(rest, run(rest)).is_none() {
            return None;
        }
        self.take_definitions(at);
        if self.entries[at].content.text.is_empty() {
            return None;
        }
        let entry = &mut self.entries[at];
        entry.block = Block::Heading { depth };
        entry.place.end = self.line.end_of_text();
        entry.lines.1 = self.line.number;
        self.line.finish();
        Some(Started::Leaf(at))
    }

    /// The last line of a paragraph is the header of a table, if this line is its delimiter row.
    fn start_table(&mut self, at: usize) -> Option<Started> {
        let line = self.line;
        if !self.options.tables
            || self.entries[at].block != Block::Paragraph
            || !matches!(line.rest().first(), Some(b'|' | b':' | b'-'))
        {
            return None;
        }
        let align = table::delimiters(&line.text[line.next..])?;
        let content = &self.entries[at].content;
        let words = without_end(&content.text);
        let from = words.rfind(['\n', '\r']).map_or(0, |end| end + 1);
        let header = &words[from..];
        let indent = header.len() - header.trim_start_matches([' ', '\t']).len();
        if table::cells(header).len() != align.len() || from > 0 && indent >= CODE_INDENT {
            return None;
        }
        let start = content.start(from + indent);
        let header = &self.text[start..start + header.len() - indent];
        let parent = self.entries[at].parent;
        self.entries[at].content.text.truncate(from);
        if from == 0 {
            // The paragraph had only the header.
            self.entries[at].content = Content::default();
        } else {
            self.entries[at].lines.1 = line.number - 2;
        }
        let rows = vec![(start, header)];
        let id = self.open(parent, Block::Table { align, rows });
        let entry = &mut self.entries[id];
        entry.place = start..line.end_of_text();
        entry.lines.0 = line.number - 1;
        self.line.finish();
        Some(Started::Leaf(id))
    }

    /// `- `, `+ `, `* `, `1. ` or `1) `
    fn start_item(&mut self, at: usize) -> Option<Started> {
        let line = self.line;
        let rest = line.rest();
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        let marker = *rest.get(digits)?;
        let start = match marker {
            b'-' | b'+' | b'*' if digits == 0 => None,
            b'.' | b')' if (1..=MOST_DIGITS).contains(&digits) => {
                Some(line.text[line.next..line.next + digits].parse().ok()?)
            }
            _ => return None,
        };
        let length = digits + 1;
        let empty = rest_is_blank(rest, length).is_some();
        if !empty && !matches!(rest.get(length), Some(b' ' | b'\t')) {
            return None;
        }
        let same =
            |block: &Block| matches!(block, Block::List { marker: other, .. } if *other == marker);
        // In the middle of words, only a list that starts with 1 can start.
        let in_words = self.entries[at].block == Block::Paragraph;
        if in_words && (empty || start.is_some_and(|start| start != 1)) {
            return None;
        }
        let list = if same(&self.entries[at].block) {
            at
        } else {
            self.open(at, Block::List { marker, start })
        };
        let item = self.open(list, Block::Item { indent: 0 });
        if !empty {
            self.entries[item].place.end = line.from + line.next + length;
        }
        self.line.skip_marker(length);
        // More than four spaces after the marker are one space, and then code.
        let gap = if empty || self.line.indent > CODE_INDENT {
            1
        } else {
            self.line.indent
        };
        self.line.skip_columns(gap);
        self.entries[item].block = Block::Item {
            indent: line.indent + length + gap,
        };
        Some(Started::Container(item))
    }

    /// Opens a block in `parent`, or in the first block above it that can hold it. Closes the
    /// blocks after that one.
    fn open(&mut self, mut parent: usize, block: Block<'a>) -> usize {
        loop {
            let holds = match self.entries[parent].block {
                Block::List { .. } => matches!(block, Block::Item { .. }),
                Block::Root | Block::Quote | Block::Item { .. } | Block::Footnote { .. } => true,
                _ => false,
            };
            if holds {
                break;
            }
            parent = self.entries[parent].parent;
        }
        while self.tip != parent {
            self.close_tip();
        }
        let id = self.entries.len();
        let depth = self.entries[parent].depth + 1;
        self.too_deep |= depth > self.options.max_depth;
        let start = self.line.from + self.line.next;
        self.entries.push(Entry {
            block,
            parent,
            depth,
            children: Vec::new(),
            content: Content::default(),
            place: start..self.line.end_of_text(),
            lines: (self.line.number, self.line.number),
        });
        self.entries[parent].children.push(id);
        self.tip = id;
        id
    }

    fn close_tip(&mut self) {
        let id = self.tip;
        let parent = self.entries[id].parent;
        self.tip = parent;
        if self.entries[id].block == Block::Paragraph {
            self.take_definitions(id);
            if self.entries[id].content.text.is_empty() {
                // It is the last child: its definitions come before it.
                self.entries[parent].children.pop();
            }
        }
    }

    /// Takes the definitions at the start of a paragraph out of it, and removes white space at the
    /// two ends of its words.
    fn take_definitions(&mut self, id: usize) {
        let mut content = std::mem::take(&mut self.entries[id].content);
        let parent = self.entries[id].parent;
        let depth = self.entries[id].depth;
        let (mut from, mut line) = (0, self.entries[id].lines.0);
        let mut found = Vec::new();
        loop {
            from += content.text[from..].len()
                - content.text[from..].trim_start_matches([' ', '\t']).len();
            let Some(definition) = link::definition(&content.text[from..]) else {
                break;
            };
            self.labels.links.insert(identifier(&definition.label));
            let ends = content.text[from..from + definition.end]
                .matches('\n')
                .count();
            found.push(self.entries.len());
            self.entries.push(Entry {
                block: Block::Definition {
                    label: definition.label,
                    url: definition.url,
                    title: definition.title,
                },
                parent,
                depth,
                children: Vec::new(),
                content: Content::default(),
                place: content.start(from)..content.end(from + definition.end),
                lines: (line, line + ends),
            });
            line += ends + 1;
            from += definition.next;
        }
        if !found.is_empty() {
            let siblings = &mut self.entries[parent].children;
            let at = siblings
                .iter()
                .rposition(|child| *child == id)
                .unwrap_or(siblings.len());
            siblings.splice(at..at, found);
        }
        let blank = [' ', '\t', '\n', '\r'];
        let words = content.text.trim_end_matches(blank).len().max(from);
        content.text.truncate(words);
        from += content.text[from..].len() - content.text[from..].trim_start_matches(blank).len();
        content.cut(from);
        let entry = &mut self.entries[id];
        entry.lines.0 = line;
        if !content.text.is_empty() {
            entry.place.start = content.start(0);
        }
        entry.content = content;
    }

    /// Puts the remaining words of the line into the block `at`, or into a new paragraph in it.
    fn add_words(&mut self, at: usize) {
        let blank = self.line.is_blank();
        let first = self.entries[at].lines.0 == self.line.number;
        match &mut self.entries[at].block {
            Block::Fenced { .. } if first => {}
            Block::IndentedCode if blank => {
                let (lines, end) = (self.entries[at].lines, self.entries[at].place.end);
                self.add_line(at);
                self.entries[at].lines = lines;
                self.entries[at].place.end = end;
            }
            Block::IndentedCode | Block::Fenced { .. } | Block::Paragraph => self.add_line(at),
            Block::Html(end) => {
                let ends = end.is_in(&self.line.text[self.line.at..]);
                self.add_line(at);
                if ends {
                    self.close_tip();
                }
            }
            Block::Table { rows, .. } => {
                if !blank {
                    let start = self.line.from + self.line.next;
                    rows.push((start, &self.line.text[self.line.next..]));
                    self.entries[at].place.end = self.line.end_of_text();
                    self.entries[at].lines.1 = self.line.number;
                }
            }
            Block::Heading { .. } | Block::Rule | Block::Definition { .. } => {}
            Block::Root
            | Block::Quote
            | Block::List { .. }
            | Block::Item { .. }
            | Block::Footnote { .. } => {
                if !blank {
                    let id = self.open(at, Block::Paragraph);
                    self.line.skip_columns(self.line.indent);
                    self.add_line(id);
                }
            }
        }
    }

    fn add_line(&mut self, id: usize) {
        let line = self.line;
        let entry = &mut self.entries[id];
        let mut at = line.at;
        if line.in_tab {
            // The remaining columns of a tab that a mark used in part.
            let spaces = &"    "[..TAB - line.column % TAB];
            entry.content.push(spaces, line.from + at);
            at += 1;
        }
        entry.content.push(&line.text[at..], line.from + at);
        entry.content.push(line.end, line.end_of_text());
        entry.lines.1 = line.number;
        entry.place.end = line.end_of_text();
    }

    /// Makes each block end after the last block in it.
    fn extend_parents(&mut self) {
        let mut order = vec![0];
        let mut next = 0;
        while let Some(&id) = order.get(next) {
            order.extend(&self.entries[id].children);
            next += 1;
        }
        for id in order.into_iter().skip(1).rev() {
            let (end, line) = (self.entries[id].place.end, self.entries[id].lines.1);
            let parent = self.entries[id].parent;
            let parent = &mut self.entries[parent];
            parent.place.end = parent.place.end.max(end);
            parent.lines.1 = parent.lines.1.max(line);
        }
    }

    /// True if a blank line is between two of the children.
    fn is_spread(&self, id: usize) -> bool {
        self.entries[id]
            .children
            .windows(2)
            .any(|pair| self.entries[pair[0]].lines.1 + 1 < self.entries[pair[1]].lines.0)
    }

    /// If the item starts with `[ ]` or `[x]`, takes that out of its words.
    fn take_checkbox(&mut self, item: usize) -> Option<bool> {
        let first = *self.entries[item].children.first()?;
        let entry = &mut self.entries[first];
        if entry.block != Block::Paragraph {
            return None;
        }
        let [b'[', mark, b']', after, _, ..] = entry.content.text.as_bytes() else {
            return None;
        };
        let checked = matches!(mark, b'x' | b'X');
        if !checked && !is_space(*mark) || !is_space(*after) {
            return None;
        }
        entry.content.cut(4);
        if entry.content.text.starts_with(['\n', '\r']) {
            // The words start on the next line.
            let words = link::skip_space(entry.content.text.as_bytes(), 0);
            entry.content.cut(words);
        }
        entry.place.start = entry.content.start(0);
        Some(checked)
    }

    /// The node of a block. Its depth has a limit, so the recursion has one also.
    fn node(&mut self, id: usize) -> Node {
        let spread = self.is_spread(id);
        let block = std::mem::replace(&mut self.entries[id].block, Block::Rule);
        let checked = match block {
            Block::Item { .. } => self.take_checkbox(id),
            _ => None,
        };
        let content = std::mem::take(&mut self.entries[id].content);
        let depth = self.entries[id].depth;
        let place = self.entries[id].place.clone();
        let mut children = Vec::new();
        for child in std::mem::take(&mut self.entries[id].children) {
            children.push(self.node(child));
        }
        let kind = match block {
            Block::Root => Kind::Root,
            Block::Quote => Kind::Blockquote,
            Block::List { start, .. } => Kind::List { start, spread },
            Block::Item { .. } => Kind::ListItem { checked, spread },
            Block::Footnote { label } => Kind::FootnoteDefinition {
                label: unescape(label),
                identifier: identifier(label),
            },
            Block::Paragraph => {
                children = self.words(&content, depth);
                Kind::Paragraph
            }
            Block::Heading { depth: level } => {
                children = self.words(&content, depth);
                Kind::Heading { depth: level }
            }
            Block::Rule => Kind::ThematicBreak,
            Block::IndentedCode => Kind::Code {
                lang: None,
                meta: None,
                value: visible(without_blank_end(&content.text).to_owned()),
            },
            Block::Fenced { fence, info, .. } => {
                let value = visible(without_end(&content.text).to_owned());
                if fence == b'$' {
                    let meta = words_or_none(info);
                    Kind::Math { meta, value }
                } else {
                    let (lang, meta) = info.split_once([' ', '\t']).unwrap_or((info, ""));
                    Kind::Code {
                        lang: words_or_none(lang),
                        meta: words_or_none(meta.trim_start_matches([' ', '\t'])),
                        value,
                    }
                }
            }
            Block::Html(_) => Kind::Html {
                value: visible(without_end(&content.text).to_owned()),
            },
            Block::Table { align, rows } => {
                children = rows
                    .into_iter()
                    .map(|(start, row)| self.row(start, row, depth + 1))
                    .collect();
                Kind::Table { align }
            }
            Block::Definition { label, url, title } => Kind::Definition {
                identifier: identifier(&label),
                label: unescape(&label),
                url,
                title,
            },
        };
        Node::new(kind, place.start, place.end, children)
    }

    fn row(&mut self, start: usize, row: &str, depth: usize) -> Node {
        let cells = table::cells(row)
            .into_iter()
            .map(|cell| {
                let words = table::words(&row[cell.words.clone()], start + cell.words.start);
                let children = self.words(&words, depth + 1);
                let (from, to) = (start + cell.place.start, start + cell.place.end);
                Node::new(Kind::TableCell, from, to, children)
            })
            .collect();
        let end = start + row.len();
        Node::new(Kind::TableRow, start, end, cells)
    }

    fn words(&mut self, content: &Content, depth: usize) -> Vec<Node> {
        let levels = self.options.max_depth.saturating_sub(depth);
        let words = Words::new(content, &self.labels, self.options.math);
        match words.read(levels) {
            Ok(nodes) => nodes,
            Err(TooDeep) => {
                self.too_deep = true;
                Vec::new()
            }
        }
    }
}
