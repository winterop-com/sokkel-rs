//! The words of a block: emphasis, links, code, math and HTML.

use std::collections::HashMap;
use std::ops::Range;

use crate::block::Labels;
use crate::emphasis::{NONE, Runs};
use crate::escape::{self, unescape, visible};
use crate::link::{self, footnote_label, identifier, skip_space};
use crate::node::{Kind, Node, ReferenceKind};
use crate::source::Content;
use crate::{TooDeep, autolink, html};

/// The part of the words that an entry is.
#[derive(Debug)]
enum Item {
    /// The list of the entries that are in no other one.
    Root,
    Text(String),
    /// A node with no children.
    Leaf(Kind),
    /// A node with the entries in it.
    Parent(Kind),
    /// A bare address. In the words of a link it is only words.
    Bare(Kind),
}

/// A part of the words, in a list of entries.
#[derive(Debug)]
struct Entry {
    item: Item,
    place: Range<usize>,
    previous: usize,
    next: usize,
    first: usize,
    last: usize,
}

/// An open `[` or `![`.
#[derive(Debug)]
struct Bracket {
    entry: usize,
    is_image: bool,
    /// False if a link is already in its words. A link cannot be in a link.
    can_link: bool,
    /// The last run of emphasis before it.
    run: usize,
    /// The byte of its `[`.
    at: usize,
}

/// The fences of code or of math in the words: for each length, the places.
type Fences = HashMap<usize, Vec<usize>>;

pub(crate) struct Words<'a> {
    content: &'a Content,
    text: &'a str,
    labels: &'a Labels,
    math: bool,
    entries: Vec<Entry>,
    runs: Runs,
    brackets: Vec<Bracket>,
    code_fences: Option<Fences>,
    math_fences: Option<Fences>,
    /// The ends of HTML that are not in the text from this byte. Without this, a search for each of
    /// many starts would read all of the text.
    absent: HashMap<&'static str, usize>,
}

/// True for the characters that can start something. All others are words.
fn is_mark(c: u8) -> bool {
    matches!(
        c,
        b'\\' | b'`' | b'$' | b'*' | b'_' | b'~' | b'[' | b']' | b'!' | b'<' | b'&' | b'\n' | b'\r'
    )
}

impl<'a> Words<'a> {
    pub fn new(content: &'a Content, labels: &'a Labels, math: bool) -> Self {
        let root = Entry {
            item: Item::Root,
            place: 0..0,
            previous: NONE,
            next: NONE,
            first: NONE,
            last: NONE,
        };
        Words {
            content,
            text: &content.text,
            labels,
            math,
            entries: vec![root],
            runs: Runs::new(),
            brackets: Vec::new(),
            code_fences: None,
            math_fences: None,
            absent: HashMap::new(),
        }
    }

    /// The nodes of the words, with no more than this number of levels.
    pub fn read(mut self, levels: usize) -> Result<Vec<Node>, TooDeep> {
        let bytes = self.text.as_bytes();
        let has_email = bytes.contains(&b'@');
        let mut emails = autolink::Emails::default();
        let (mut from, mut at) = (0, 0);
        while at < bytes.len() {
            if autolink::can_start(bytes, at, has_email)
                && let Some(bare) = autolink::find(self.text, at, &mut emails)
            {
                self.add_text(from..at);
                (at, from) = (bare.place.end, bare.place.end);
                let words = Item::Text(self.text[bare.place.clone()].to_owned());
                let kind = Kind::Link {
                    url: bare.url,
                    title: None,
                };
                self.add_around(Item::Bare(kind), words, bare.place.clone(), bare.place);
            } else if is_mark(bytes[at]) {
                // The white space at the end of a line is not part of the words.
                let end = if matches!(bytes[at], b'\n' | b'\r') {
                    from + self.text[from..at].trim_end_matches([' ', '\t']).len()
                } else {
                    at
                };
                self.add_text(from..end);
                at = self.mark(at);
                from = at;
            } else {
                at += 1;
            }
        }
        self.add_text(from..at);
        self.resolve_emphasis(NONE);
        self.nodes(0, levels)
    }

    /// Reads the mark at `at`, and gives the byte after the part that it read.
    fn mark(&mut self, at: usize) -> usize {
        let bytes = self.text.as_bytes();
        let end = match bytes[at] {
            b'\\' => self.backslash(at),
            b'`' => self.fenced(at),
            b'$' if self.math => self.fenced(at),
            b'*' | b'_' | b'~' => Some(self.emphasis(at)),
            b'[' => Some(self.open_bracket(at, at)),
            b'!' if bytes.get(at + 1) == Some(&b'[') => Some(self.open_bracket(at, at + 1)),
            b']' => self.close_bracket(at),
            b'<' => self.angle(at),
            b'&' => escape::reference(self.text, at).map(|(characters, end)| {
                self.add(Item::Text(characters), at..end);
                end
            }),
            b'\n' | b'\r' => Some(self.line_end(at)),
            _ => None,
        };
        end.unwrap_or_else(|| {
            self.add_text(at..at + 1);
            at + 1
        })
    }

    /// Adds an entry after the last one in the root.
    fn add(&mut self, item: Item, place: Range<usize>) -> usize {
        let id = self.entries.len();
        let previous = self.entries[0].last;
        self.entries.push(Entry {
            item,
            place,
            previous,
            next: NONE,
            first: NONE,
            last: NONE,
        });
        match self.entries.get_mut(previous) {
            Some(entry) => entry.next = id,
            None => self.entries[0].first = id,
        }
        self.entries[0].last = id;
        id
    }

    fn add_text(&mut self, place: Range<usize>) {
        if !place.is_empty() {
            let words = self.text[place.clone()].to_owned();
            self.add(Item::Text(words), place);
        }
    }

    /// Adds an entry with one other entry in it.
    fn add_around(&mut self, item: Item, inner: Item, place: Range<usize>, inside: Range<usize>) {
        let id = self.add(item, place);
        let child = self.entries.len();
        self.entries.push(Entry {
            item: inner,
            place: inside,
            previous: NONE,
            next: NONE,
            first: NONE,
            last: NONE,
        });
        (self.entries[id].first, self.entries[id].last) = (child, child);
    }

    /// Puts the entries after `before` into a new entry, which then comes after `before`. They end
    /// before `after`, or at the end of the root if that is [`NONE`].
    fn wrap(&mut self, before: usize, after: usize, kind: Kind, place: Range<usize>) -> usize {
        let id = self.entries.len();
        let first = self.entries[before].next;
        let last = match self.entries.get(after) {
            Some(entry) => entry.previous,
            None => self.entries[0].last,
        };
        let is_empty = first == after;
        self.entries.push(Entry {
            item: Item::Parent(kind),
            place,
            previous: before,
            next: after,
            first: if is_empty { NONE } else { first },
            last: if is_empty { NONE } else { last },
        });
        if !is_empty {
            self.entries[first].previous = NONE;
            self.entries[last].next = NONE;
        }
        self.entries[before].next = id;
        match self.entries.get_mut(after) {
            Some(entry) => entry.previous = id,
            None => self.entries[0].last = id,
        }
        id
    }

    /// Takes an entry out of the root.
    fn remove(&mut self, id: usize) {
        let (previous, next) = (self.entries[id].previous, self.entries[id].next);
        match self.entries.get_mut(previous) {
            Some(entry) => entry.next = next,
            None => self.entries[0].first = next,
        }
        match self.entries.get_mut(next) {
            Some(entry) => entry.previous = previous,
            None => self.entries[0].last = previous,
        }
    }

    /// `\*`, or a line end that shows.
    fn backslash(&mut self, at: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        if escape::escapes(bytes, at) {
            let words = Item::Text(self.text[at + 1..at + 2].to_owned());
            self.add(words, at..at + 2);
            return Some(at + 2);
        }
        if !matches!(bytes.get(at + 1), Some(b'\n' | b'\r')) {
            return None;
        }
        let end = self.after_line_end(at + 1);
        self.add(Item::Leaf(Kind::Break), at..end);
        Some(skip_space(bytes, end))
    }

    fn after_line_end(&self, at: usize) -> usize {
        at + if self.text[at..].starts_with("\r\n") {
            2
        } else {
            1
        }
    }

    /// The end of a line. Two spaces before it make it show.
    fn line_end(&mut self, at: usize) -> usize {
        let end = self.after_line_end(at);
        let words = self.text[..at].trim_end_matches([' ', '\t']).len();
        let blank = &self.text[words..at];
        if blank.len() >= 2 && !blank.contains('\t') {
            self.add(Item::Leaf(Kind::Break), words..end);
        } else {
            self.add(Item::Text(self.text[at..end].to_owned()), at..end);
        }
        skip_space(self.text.as_bytes(), end)
    }

    /// Code between two fences of backticks, or math between two of dollars.
    fn fenced(&mut self, at: usize) -> Option<usize> {
        let text = self.text;
        let bytes = text.as_bytes();
        let mark = bytes[at];
        let length = bytes[at..].iter().take_while(|c| **c == mark).count();
        let fences = if mark == b'`' {
            &mut self.code_fences
        } else {
            &mut self.math_fences
        };
        let fences = fences.get_or_insert_with(|| {
            let mut fences = Fences::new();
            let mut i = 0;
            while i < bytes.len() {
                let length = bytes[i..].iter().take_while(|c| **c == mark).count();
                if length > 0 {
                    fences.entry(length).or_default().push(i);
                }
                i += length.max(1);
            }
            fences
        });
        let start = at + length;
        let close = fences.get(&length).and_then(|places| {
            let next = places.partition_point(|place| *place < start);
            places.get(next).copied()
        });
        let Some(close) = close else {
            self.add_text(at..start);
            return Some(start);
        };
        let mut value = &text[start..close];
        // One space at the two ends is not part of the code, so that it can start with a backtick.
        let space = [' ', '\n', '\r'];
        if value.len() > 1
            && value.starts_with(space)
            && value.ends_with(space)
            && value.contains(|c| !space.contains(&c))
        {
            value = &value[if value.starts_with("\r\n") { 2 } else { 1 }..];
            value = &value[..value.len() - if value.ends_with("\r\n") { 2 } else { 1 }];
        }
        let value = visible(value.to_owned());
        let kind = if mark == b'`' {
            Kind::InlineCode { value }
        } else {
            Kind::InlineMath { value }
        };
        self.add(Item::Leaf(kind), at..close + length);
        Some(close + length)
    }

    /// A run of `*`, `_` or `~`.
    fn emphasis(&mut self, at: usize) -> usize {
        let bytes = self.text.as_bytes();
        let mark = bytes[at];
        let length = bytes[at..].iter().take_while(|c| **c == mark).count();
        let end = at + length;
        let entry = self.add(Item::Text(self.text[at..end].to_owned()), at..end);
        if mark != b'~' || length <= 2 {
            let before = self.text[..at].chars().next_back();
            let after = self.text[end..].chars().next();
            self.runs.add(entry, mark, length, before, after);
        }
        end
    }

    fn resolve_emphasis(&mut self, bottom: usize) {
        let mut runs = std::mem::replace(&mut self.runs, Runs::new());
        runs.resolve(bottom, &mut |open, close, count| {
            // The marks next to the words belong to the emphasis.
            let start = self.entries[open.entry].place.start + open.length;
            let end = self.entries[close.entry].place.end - close.length;
            self.entries[open.entry].place.end = start;
            self.entries[close.entry].place.start = end;
            for (entry, length) in [(open.entry, open.length), (close.entry, close.length)] {
                if let Item::Text(words) = &mut self.entries[entry].item {
                    words.truncate(length);
                }
            }
            let kind = match (open.mark, count) {
                (b'~', _) => Kind::Delete,
                (_, 2) => Kind::Strong,
                _ => Kind::Emphasis,
            };
            self.wrap(open.entry, close.entry, kind, start..end);
            for run in [open, close] {
                if run.length == 0 {
                    self.remove(run.entry);
                }
            }
        });
        self.runs = runs;
    }

    /// `[` or `![`. `at` is the first byte, and `bracket` is the byte of the `[`.
    fn open_bracket(&mut self, at: usize, bracket: usize) -> usize {
        let end = bracket + 1;
        let entry = self.add(Item::Text(self.text[at..end].to_owned()), at..end);
        self.brackets.push(Bracket {
            entry,
            is_image: bracket > at,
            can_link: true,
            run: self.runs.last,
            at: bracket,
        });
        end
    }

    /// The `]` at `at`. If it ends a link, an image or a footnote, gives the byte after that.
    fn close_bracket(&mut self, at: usize) -> Option<usize> {
        let bracket = self.brackets.pop()?;
        if let Some(end) = self.footnote(&bracket, at) {
            return Some(end);
        }
        if !bracket.can_link {
            return None;
        }
        let (kind, end) = self
            .address_after(&bracket, at)
            .or_else(|| self.label_after(&bracket, at))?;
        self.resolve_emphasis(bracket.run);
        let start = self.entries[bracket.entry].place.start;
        let id = self.wrap(bracket.entry, NONE, kind, start..end);
        self.remove(bracket.entry);
        if !bracket.is_image {
            for outer in self.brackets.iter_mut().rev() {
                if !outer.is_image {
                    if !outer.can_link {
                        break;
                    }
                    outer.can_link = false;
                }
            }
            self.unlink(id);
        }
        Some(end)
    }

    /// `[^label]`, with the `]` at `at`.
    fn footnote(&mut self, bracket: &Bracket, at: usize) -> Option<usize> {
        let end = footnote_label(self.text.as_bytes(), bracket.at).filter(|end| *end == at + 1)?;
        let label = &self.text[bracket.at + 2..at];
        let identifier = identifier(label);
        if !self.labels.footnotes.contains(&identifier) {
            return None;
        }
        self.runs.clear_after(bracket.run);
        // The entries after the bracket are the label. Before the `[`, a `!` is a word.
        self.entries[bracket.entry].next = NONE;
        self.entries[0].last = bracket.entry;
        if bracket.is_image {
            let entry = &mut self.entries[bracket.entry];
            entry.item = Item::Text("!".to_owned());
            entry.place.end = bracket.at;
        } else {
            self.remove(bracket.entry);
        }
        let label = unescape(label);
        let kind = Kind::FootnoteReference { label, identifier };
        self.add(Item::Leaf(kind), bracket.at..end);
        Some(end)
    }

    /// `(url "title")` after the `]` at `at`.
    fn address_after(&self, bracket: &Bracket, at: usize) -> Option<(Kind, usize)> {
        let bytes = self.text.as_bytes();
        if bytes.get(at + 1) != Some(&b'(') {
            return None;
        }
        let (url, after_url) = link::address(bytes, skip_space(bytes, at + 2))?;
        let next = skip_space(bytes, after_url);
        let titled = (next > after_url)
            .then(|| link::title(bytes, next))
            .flatten();
        let (title, close) = match titled {
            Some(end) => (
                Some(unescape(&self.text[next + 1..end - 1])),
                skip_space(bytes, end),
            ),
            None => (None, next),
        };
        if bytes.get(close) != Some(&b')') {
            return None;
        }
        let url = unescape(&self.text[url]);
        let kind = if bracket.is_image {
            let alt = String::new();
            Kind::Image { alt, url, title }
        } else {
            Kind::Link { url, title }
        };
        Some((kind, close + 1))
    }

    /// `[label]`, `[]` or nothing after the `]` at `at`, if the label has a definition.
    fn label_after(&self, bracket: &Bracket, at: usize) -> Option<(Kind, usize)> {
        let bytes = self.text.as_bytes();
        let (label, reference, end) = if let Some(end) = link::label(bytes, at + 1) {
            (at + 2..end - 1, ReferenceKind::Full, end)
        } else {
            let words = link::label(bytes, bracket.at).filter(|end| *end == at + 1)?;
            let label = bracket.at + 1..words - 1;
            if bytes[at + 1..].starts_with(b"[]") {
                (label, ReferenceKind::Collapsed, at + 3)
            } else {
                (label, ReferenceKind::Shortcut, at + 1)
            }
        };
        let label = &self.text[label];
        let identifier = identifier(label);
        if !self.labels.links.contains(&identifier) {
            return None;
        }
        let label = unescape(label);
        let kind = if bracket.is_image {
            Kind::ImageReference {
                alt: String::new(),
                label,
                identifier,
                reference,
            }
        } else {
            Kind::LinkReference {
                label,
                identifier,
                reference,
            }
        };
        Some((kind, end))
    }

    /// Makes each bare address in a link only words.
    fn unlink(&mut self, id: usize) {
        let mut open = vec![self.entries[id].first];
        while let Some(mut at) = open.pop() {
            while at != NONE {
                let first = self.entries[at].first;
                if matches!(self.entries[at].item, Item::Bare(_)) {
                    let words = std::mem::replace(&mut self.entries[first].item, Item::Root);
                    self.entries[at].item = words;
                    self.entries[at].first = NONE;
                } else if first != NONE {
                    open.push(first);
                }
                at = self.entries[at].next;
            }
        }
    }

    /// `<url>`, `<me@example.org>` or HTML.
    fn angle(&mut self, at: usize) -> Option<usize> {
        let bytes = self.text.as_bytes();
        let length = bytes[at + 1..]
            .iter()
            .take_while(|c| **c > b' ' && !matches!(c, b'<' | b'>' | 127))
            .count();
        let close = at + 1 + length;
        if bytes.get(close) == Some(&b'>')
            && let Some(url) = address_in_angles(&self.text[at + 1..close])
        {
            let words = Item::Text(self.text[at + 1..close].to_owned());
            let link = Item::Parent(Kind::Link { url, title: None });
            self.add_around(link, words, at..close + 1, at + 1..close);
            return Some(close + 1);
        }
        let end = self.html(at)?;
        let value = visible(self.text[at..end].to_owned());
        self.add(Item::Leaf(Kind::Html { value }), at..end);
        Some(end)
    }

    /// The end of the HTML at `at`.
    fn html(&mut self, at: usize) -> Option<usize> {
        let rest = &self.text[at..];
        for (start, end) in [("<!-->", 5), ("<!--->", 6)] {
            if rest.starts_with(start) {
                return Some(at + end);
            }
        }
        let kinds = [("<!--", "-->"), ("<?", "?>"), ("<![CDATA[", "]]>")];
        for (start, end) in kinds {
            if rest.starts_with(start) {
                return self.find(at + start.len(), end);
            }
        }
        if let [b'<', b'!', letter, ..] = rest.as_bytes()
            && letter.is_ascii_alphabetic()
        {
            return self.find(at + 2, ">");
        }
        html::tag(self.text.as_bytes(), at)
    }

    /// The byte after the first `end` from `from`.
    fn find(&mut self, from: usize, end: &'static str) -> Option<usize> {
        if self.absent.get(end).is_some_and(|absent| *absent <= from) {
            return None;
        }
        let found = self.text[from..].find(end);
        if found.is_none() {
            self.absent.insert(end, from);
        }
        found.map(|length| from + length + end.len())
    }

    /// The nodes in an entry, with no more than this number of levels.
    fn nodes(&mut self, id: usize, levels: usize) -> Result<Vec<Node>, TooDeep> {
        let mut nodes: Vec<Node> = Vec::new();
        let mut at = self.entries[id].first;
        if at != NONE && levels == 0 {
            return Err(TooDeep);
        }
        while at != NONE {
            let item = std::mem::replace(&mut self.entries[at].item, Item::Root);
            let place = self.entries[at].place.clone();
            let (kind, children) = match item {
                Item::Root => {
                    at = self.entries[at].next;
                    continue;
                }
                Item::Text(value) => (Kind::Text { value }, Vec::new()),
                Item::Leaf(kind) => (kind, Vec::new()),
                Item::Parent(kind) | Item::Bare(kind) => {
                    let children = self.nodes(at, levels - 1)?;
                    with_alt(kind, children)
                }
            };
            let start = self.content.start(place.start);
            let end = self.content.end(place.end);
            if let Kind::Text { value } = &kind
                && let Some(last) = nodes.last_mut()
                && let Kind::Text { value: words } = &mut last.kind
            {
                words.push_str(value);
                last.place.end.offset = end;
            } else {
                nodes.push(Node::new(kind, start, end, children));
            }
            at = self.entries[at].next;
        }
        for node in &mut nodes {
            if let Kind::Text { value } = &mut node.kind {
                *value = visible(std::mem::take(value));
            }
        }
        Ok(nodes)
    }
}

/// An image has the words in it as its `alt`, and has no children.
fn with_alt(mut kind: Kind, children: Vec<Node>) -> (Kind, Vec<Node>) {
    let (Kind::Image { alt, .. } | Kind::ImageReference { alt, .. }) = &mut kind else {
        return (kind, children);
    };
    for child in &children {
        child.each(&mut |node| match &node.kind {
            Kind::Html { .. } => {}
            Kind::Image { alt: words, .. } | Kind::ImageReference { alt: words, .. } => {
                alt.push_str(words);
            }
            kind => alt.push_str(kind.value().unwrap_or_default()),
        });
    }
    (kind, Vec::new())
}

/// The address of `<words>`, if `words` is a URL with a scheme or an email address.
fn address_in_angles(words: &str) -> Option<String> {
    let letter = |c: u8| c.is_ascii_alphanumeric();
    if let Some((scheme, _)) = words.split_once(':')
        && (2..=32).contains(&scheme.len())
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme
            .bytes()
            .all(|c| letter(c) || matches!(c, b'+' | b'.' | b'-'))
    {
        return Some(words.to_owned());
    }
    let (name, domain) = words.split_once('@')?;
    let is_part = |part: &str| {
        (1..=63).contains(&part.len())
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part.bytes().all(|c| letter(c) || c == b'-')
    };
    let valid = !name.is_empty()
        && name
            .bytes()
            .all(|c| letter(c) || b".!#$%&'*+/=?^_`{|}~-".contains(&c))
        && domain.split('.').all(is_part);
    valid.then(|| format!("mailto:{words}"))
}
