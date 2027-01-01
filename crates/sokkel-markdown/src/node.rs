//! The tree: its nodes, their kinds and their places.

/// A place in the text, before one of its bytes.
///
/// ```
/// use sokkel_markdown::parse;
///
/// let tree = parse("one\n\ntwo\n")?;
/// let two = &tree.children[1];
/// assert_eq!((two.place.start.line, two.place.start.column), (3, 1));
/// assert_eq!(two.place.start.offset, 5);
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point {
    /// The line. The first line is 1.
    pub line: usize,
    /// The byte in the line. The first byte is 1.
    pub column: usize,
    /// The byte in the text. The first byte is 0.
    pub offset: usize,
}

/// Where a node is in the text. The end is after the last byte of the node.
///
/// ```
/// use sokkel_markdown::parse;
///
/// let text = "a *b* c";
/// let tree = parse(text)?;
/// let emphasis = &tree.children[0].children[1];
/// assert_eq!(&text[emphasis.place.range()], "*b*");
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Place {
    /// The start of the node.
    pub start: Point,
    /// The end of the node.
    pub end: Point,
}

impl Place {
    /// The bytes of the node in the text.
    ///
    /// ```
    /// use sokkel_markdown::parse;
    ///
    /// let text = "# Title\n\nWords";
    /// let tree = parse(text)?;
    /// assert_eq!(&text[tree.children[0].place.range()], "# Title");
    /// # Ok::<(), sokkel_markdown::TooDeep>(())
    /// ```
    pub fn range(&self) -> std::ops::Range<usize> {
        self.start.offset..self.end.offset
    }

    /// A place with only its offsets. [`crate::parse`] adds the lines at the end.
    pub(crate) fn offsets(start: usize, end: usize) -> Self {
        let at = |offset| Point {
            offset,
            ..Point::default()
        };
        Place {
            start: at(start),
            end: at(end.max(start)),
        }
    }
}

/// The alignment of a column in a table.
///
/// ```
/// use sokkel_markdown::{Align, Kind, parse};
///
/// let tree = parse("| a | b |\n|---|--:|\n")?;
/// let Kind::Table { align } = &tree.children[0].kind else {
///     return Ok(());
/// };
/// assert_eq!(align, &[Align::None, Align::Right]);
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    /// `---`: the table does not tell.
    None,
    /// `:--`
    Left,
    /// `:-:`
    Center,
    /// `--:`
    Right,
}

/// How a text refers to a definition.
///
/// ```
/// use sokkel_markdown::{Kind, ReferenceKind, parse};
///
/// let tree = parse("[words][a]\n\n[a]: /url\n")?;
/// let link = &tree.children[0].children[0];
/// assert!(matches!(
///     link.kind,
///     Kind::LinkReference {
///         reference: ReferenceKind::Full,
///         ..
///     }
/// ));
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceKind {
    /// `[label]`
    Shortcut,
    /// `[label][]`
    Collapsed,
    /// `[words][label]`
    Full,
}

/// The format of the properties at the top of a text.
///
/// ```
/// use sokkel_markdown::{Format, Kind, Options, parse_with};
///
/// let options = Options {
///     frontmatter: true,
///     ..Options::default()
/// };
/// let tree = parse_with("---\na: 1\n---\n", &options)?;
/// assert!(matches!(
///     &tree.children[0].kind,
///     Kind::Frontmatter { format: Format::Yaml, value } if value == "a: 1"
/// ));
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Between two `---` lines.
    Yaml,
    /// Between two `+++` lines.
    Toml,
}

/// What a node is, with its own data. The names and the fields are those of
/// [mdast](https://github.com/syntax-tree/mdast).
///
/// ```
/// use sokkel_markdown::{Kind, parse};
///
/// let tree = parse("## Two")?;
/// assert_eq!(tree.children[0].kind, Kind::Heading { depth: 2 });
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// The full text.
    Root,
    /// Words.
    Paragraph,
    /// `# Words`, or words with a line of `=` or `-` below them.
    Heading {
        /// The level, from 1 to 6.
        depth: u8,
    },
    /// `---`, `***` or `___`.
    ThematicBreak,
    /// `> ...`
    Blockquote,
    /// A list. Its children are of the kind [`Kind::ListItem`].
    List {
        /// The first number. `None` if the list has no numbers.
        start: Option<u64>,
        /// True if a blank line is between two of its items.
        spread: bool,
    },
    /// An item of a list.
    ListItem {
        /// True for `[x]`, false for `[ ]`, and `None` if the item is not a task.
        checked: Option<bool>,
        /// True if a blank line is between two of its children.
        spread: bool,
    },
    /// HTML, as a block or in words.
    Html {
        /// The HTML as it is in the text.
        value: String,
    },
    /// A block of code.
    Code {
        /// The first word after the fence.
        lang: Option<String>,
        /// The other words after the fence.
        meta: Option<String>,
        /// The code, without its last line end.
        value: String,
    },
    /// A `$$` block.
    Math {
        /// The words after the first `$$`.
        meta: Option<String>,
        /// The math, without its last line end.
        value: String,
    },
    /// `[label]: url "title"`
    Definition {
        /// The label as it is in the text.
        label: String,
        /// The label in the form that finds its references.
        identifier: String,
        /// The address.
        url: String,
        /// The title.
        title: Option<String>,
    },
    /// `[^label]: ...`
    FootnoteDefinition {
        /// The label as it is in the text.
        label: String,
        /// The label in the form that finds its references.
        identifier: String,
    },
    /// A table. Its children are of the kind [`Kind::TableRow`], and the first is the header.
    Table {
        /// The alignment of each column.
        align: Vec<Align>,
    },
    /// A row of a table. It can have fewer or more cells than the header.
    TableRow,
    /// A cell of a table.
    TableCell,
    /// The properties at the top. See [`crate::Options::frontmatter`].
    Frontmatter {
        /// The format.
        format: Format,
        /// The lines between the two fences.
        value: String,
    },
    /// Words with no marks. Two such nodes never come one after the other.
    Text {
        /// The words. A line end stays a line end.
        value: String,
    },
    /// `*words*`
    Emphasis,
    /// `**words**`
    Strong,
    /// `~~words~~`
    Delete,
    /// `` `code` ``
    InlineCode {
        /// The code. A line end stays a line end.
        value: String,
    },
    /// `$math$`
    InlineMath {
        /// The math. A line end stays a line end.
        value: String,
    },
    /// A line end that shows: two spaces or `\` at the end of a line.
    Break,
    /// `[words](url "title")`, `<url>` or a bare address.
    Link {
        /// The address. An address with no scheme, such as `www.example.org`, gets one.
        url: String,
        /// The title.
        title: Option<String>,
    },
    /// `![alt](url "title")`
    Image {
        /// The words for a person who does not see the image.
        alt: String,
        /// The address.
        url: String,
        /// The title.
        title: Option<String>,
    },
    /// `[words][label]`, if the text has a definition of the label.
    LinkReference {
        /// The label as it is in the text.
        label: String,
        /// The label in the form that finds its definition.
        identifier: String,
        /// How the text refers to the definition.
        reference: ReferenceKind,
    },
    /// `![alt][label]`, if the text has a definition of the label.
    ImageReference {
        /// The words for a person who does not see the image.
        alt: String,
        /// The label as it is in the text.
        label: String,
        /// The label in the form that finds its definition.
        identifier: String,
        /// How the text refers to the definition.
        reference: ReferenceKind,
    },
    /// `[^label]`, if the text has a definition of the label.
    FootnoteReference {
        /// The label as it is in the text.
        label: String,
        /// The label in the form that finds its definition.
        identifier: String,
    },
}

impl Kind {
    /// The name of the kind in mdast, the `type` of a node.
    ///
    /// ```
    /// use sokkel_markdown::Kind;
    ///
    /// assert_eq!(Kind::ThematicBreak.name(), "thematicBreak");
    /// ```
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Root => "root",
            Kind::Paragraph => "paragraph",
            Kind::Heading { .. } => "heading",
            Kind::ThematicBreak => "thematicBreak",
            Kind::Blockquote => "blockquote",
            Kind::List { .. } => "list",
            Kind::ListItem { .. } => "listItem",
            Kind::Html { .. } => "html",
            Kind::Code { .. } => "code",
            Kind::Math { .. } => "math",
            Kind::Definition { .. } => "definition",
            Kind::FootnoteDefinition { .. } => "footnoteDefinition",
            Kind::Table { .. } => "table",
            Kind::TableRow => "tableRow",
            Kind::TableCell => "tableCell",
            Kind::Frontmatter {
                format: Format::Yaml,
                ..
            } => "yaml",
            Kind::Frontmatter {
                format: Format::Toml,
                ..
            } => "toml",
            Kind::Text { .. } => "text",
            Kind::Emphasis => "emphasis",
            Kind::Strong => "strong",
            Kind::Delete => "delete",
            Kind::InlineCode { .. } => "inlineCode",
            Kind::InlineMath { .. } => "inlineMath",
            Kind::Break => "break",
            Kind::Link { .. } => "link",
            Kind::Image { .. } => "image",
            Kind::LinkReference { .. } => "linkReference",
            Kind::ImageReference { .. } => "imageReference",
            Kind::FootnoteReference { .. } => "footnoteReference",
        }
    }

    /// The text that a node without children holds: words, code, math, HTML or properties.
    ///
    /// ```
    /// use sokkel_markdown::parse;
    ///
    /// let tree = parse("`a`")?;
    /// assert_eq!(tree.children[0].children[0].kind.value(), Some("a"));
    /// assert_eq!(tree.kind.value(), None);
    /// # Ok::<(), sokkel_markdown::TooDeep>(())
    /// ```
    pub fn value(&self) -> Option<&str> {
        match self {
            Kind::Html { value }
            | Kind::Code { value, .. }
            | Kind::Math { value, .. }
            | Kind::Frontmatter { value, .. }
            | Kind::Text { value }
            | Kind::InlineCode { value }
            | Kind::InlineMath { value } => Some(value),
            _ => None,
        }
    }
}

/// A node of the tree.
///
/// ```
/// use sokkel_markdown::{Kind, parse};
///
/// let tree = parse("- one\n- two\n")?;
/// let list = &tree.children[0];
/// assert!(matches!(list.kind, Kind::List { start: None, spread: false }));
/// assert_eq!(list.children.len(), 2);
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// What the node is.
    pub kind: Kind,
    /// Where it is in the text.
    pub place: Place,
    /// The nodes in it, in the sequence of the text.
    pub children: Vec<Node>,
}

impl Node {
    pub(crate) fn new(kind: Kind, start: usize, end: usize, children: Vec<Node>) -> Self {
        Node {
            kind,
            place: Place::offsets(start, end),
            children,
        }
    }

    /// The words of the node and of all nodes in it, with no marks. An image gives its `alt`.
    ///
    /// ```
    /// use sokkel_markdown::parse;
    ///
    /// let tree = parse("# The *first* `word`")?;
    /// assert_eq!(tree.children[0].plain_text(), "The first word");
    /// # Ok::<(), sokkel_markdown::TooDeep>(())
    /// ```
    pub fn plain_text(&self) -> String {
        let mut text = String::new();
        self.each(&mut |node| match &node.kind {
            Kind::Image { alt, .. } | Kind::ImageReference { alt, .. } => text.push_str(alt),
            kind => text.push_str(kind.value().unwrap_or_default()),
        });
        text
    }

    /// Visits this node and then each node in it, in the sequence of the text.
    ///
    /// ```
    /// use sokkel_markdown::parse;
    ///
    /// let mut names = Vec::new();
    /// parse("a *b*")?.each(&mut |node| names.push(node.kind.name()));
    /// assert_eq!(names, ["root", "paragraph", "text", "emphasis", "text"]);
    /// # Ok::<(), sokkel_markdown::TooDeep>(())
    /// ```
    pub fn each<'n>(&'n self, visit: &mut dyn FnMut(&'n Node)) {
        visit(self);
        for child in &self.children {
            child.each(visit);
        }
    }
}
