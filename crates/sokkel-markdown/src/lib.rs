//! Reads Markdown into a tree: CommonMark, the additions of GitHub (tables,
//! tasks, footnotes, strikethrough and bare addresses), and `$` math.
//!
//! The tree has the nodes of [mdast](https://github.com/syntax-tree/mdast),
//! which the JavaScript tools of remark also use. Each node has its place in
//! the text. The crate makes no HTML. The program draws the tree.
//!
//! Contents:
//!
//! - [Quick start](#quick-start)
//! - [The tree](#the-tree)
//! - [Places](#places)
//! - [Options](#options)
//! - [Text from other persons](#text-from-other-persons)
//! - [Differences from remark](#differences-from-remark)
//!
//! Runnable programs are in the crate's `examples/` directory. Run
//! `cargo run --example tree -- FILE`, or the same command for `headings`.
//!
//! # Quick start
//!
//! ```
//! use sokkel_markdown::{Kind, parse};
//!
//! let tree = parse("# Moons\n\nThe *largest* is [Ganymede](/ganymede).\n")?;
//! assert_eq!(tree.children[0].kind, Kind::Heading { depth: 1 });
//! assert_eq!(tree.children[0].plain_text(), "Moons");
//!
//! let mut addresses = Vec::new();
//! tree.each(&mut |node| {
//!     if let Kind::Link { url, .. } = &node.kind {
//!         addresses.push(url.as_str());
//!     }
//! });
//! assert_eq!(addresses, ["/ganymede"]);
//! # Ok::<(), sokkel_markdown::TooDeep>(())
//! ```
//!
//! # The tree
//!
//! A [`Node`] has a [`Kind`], a [`Place`] and the nodes in it. The kind has the
//! data of the node, for example the address of a link. [`Node::each`] visits
//! all nodes, and [`Node::plain_text`] gives the words without the marks.
//!
//! A reference such as `[words][label]` stays a reference, and its definition
//! stays in the tree. Thus a program can write the text again, or check each
//! definition. If the text has no definition of the label, the reference is
//! only words.
//!
//! ```
//! use sokkel_markdown::parse;
//!
//! let tree = parse("[a] and [b]\n\n[a]: /url\n")?;
//! let names: Vec<_> = tree.children[0].children.iter().map(|n| n.kind.name()).collect();
//! assert_eq!(names, ["linkReference", "text"]);
//! # Ok::<(), sokkel_markdown::TooDeep>(())
//! ```
//!
//! # Places
//!
//! [`Place::range`] gives the bytes of a node. They are always at the boundary
//! of a character. A [`Point`] also has the line and the column.
//!
//! The words of a node can be different from the bytes in its place. `\*` is
//! the word `*`, and the marks of a quote are not part of the words in it.
//!
//! # Options
//!
//! [`parse`] reads CommonMark and the additions of GitHub. [`parse_with`] has
//! [`Options`]: it can also read `$` math and the properties at the top of the
//! text, and it can read a text without tables.
//!
//! # Text from other persons
//!
//! The reader accepts each text. It does not panic, and its time grows with the
//! length of the text, also for a text that somebody made to be slow.
//!
//! A text can have thousands of quotes or lists in each other. A program that
//! goes through such a tree with recursion uses all of its stack. Thus the tree
//! has a maximum depth, [`Options::max_depth`]. For a deeper text, the result is
//! [`TooDeep`], and the program can show the text as it is.
//!
//! HTML in the text is in the tree as it is. Before you put it in a page,
//! remove the parts that are not safe.
//!
//! # Differences from remark
//!
//! For usual texts, the tree is equal to the tree of remark with `remark-gfm` and
//! `remark-math`. The tests compare 652 examples of CommonMark and 1,000 random
//! texts. These differences stay:
//!
//! - Some bare addresses next to other marks have a different end.
//! - After indented code, the reader follows CommonMark for the start of a list.
//!   remark does not start some of these lists.
//! - A column counts bytes. In remark, it counts the units of UTF-16.
//! - The place of a node has small differences at white space.

#![warn(missing_docs)]

mod autolink;
mod block;
mod emphasis;
mod escape;
mod html;
mod inline;
mod link;
mod node;
mod source;
mod table;

pub use node::{Align, Format, Kind, Node, Place, Point, ReferenceKind};

/// What the reader reads, and the maximum depth of the tree.
///
/// ```
/// use sokkel_markdown::{Options, parse_with};
///
/// let options = Options {
///     math: true,
///     ..Options::default()
/// };
/// let tree = parse_with("$a^2$", &options)?;
/// assert_eq!(tree.children[0].children[0].kind.name(), "inlineMath");
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Read tables. The default is true.
    pub tables: bool,
    /// Read `$math$` and `$$` blocks. The default is false, because a `$` is also money.
    pub math: bool,
    /// Read the properties at the top, between two `---` lines (YAML) or two `+++` lines (TOML).
    /// The default is false. The reader gives their text, and does not read the values.
    pub frontmatter: bool,
    /// The maximum number of nodes from the root to the deepest node, with the two of them. The
    /// default is 200. A level of a list is two nodes.
    pub max_depth: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            tables: true,
            math: false,
            frontmatter: false,
            max_depth: 200,
        }
    }
}

/// The tree of the text is deeper than [`Options::max_depth`].
///
/// ```
/// use sokkel_markdown::{TooDeep, parse};
///
/// assert_eq!(parse(&">".repeat(1000)), Err(TooDeep));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooDeep;

impl std::fmt::Display for TooDeep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the text has too many levels")
    }
}

impl std::error::Error for TooDeep {}

/// Reads CommonMark with the additions of GitHub.
///
/// ```
/// use sokkel_markdown::{Kind, parse};
///
/// let tree = parse("- [x] done\n")?;
/// let item = &tree.children[0].children[0];
/// assert!(matches!(item.kind, Kind::ListItem { checked: Some(true), .. }));
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
///
/// # Errors
///
/// [`TooDeep`] if the tree has more than 200 levels.
pub fn parse(text: &str) -> Result<Node, TooDeep> {
    parse_with(text, &Options::default())
}

/// Reads the text with [`Options`].
///
/// ```
/// use sokkel_markdown::{Options, parse_with};
///
/// let options = Options {
///     tables: false,
///     ..Options::default()
/// };
/// let tree = parse_with("| a |\n|---|\n", &options)?;
/// assert_eq!(tree.children[0].kind.name(), "paragraph");
/// # Ok::<(), sokkel_markdown::TooDeep>(())
/// ```
///
/// # Errors
///
/// [`TooDeep`] if the tree is deeper than [`Options::max_depth`].
pub fn parse_with(text: &str, options: &Options) -> Result<Node, TooDeep> {
    block::Reader::new(text, options).read()
}
