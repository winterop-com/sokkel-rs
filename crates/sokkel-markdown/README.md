# sokkel-markdown

Reads Markdown into a tree: CommonMark, the additions of GitHub (tables, tasks,
footnotes, strikethrough and bare addresses), and `$` math. Each node has its
place in the text. The crate makes no HTML. The program draws the tree.

- [Quick start](#quick-start)
- [The tree](#the-tree)
- [Options](#options)
- [Text from other persons](#text-from-other-persons)
- [Examples](#examples)
- [Compared with other readers](#compared-with-other-readers)
- [Tests](#tests)
- [Not included](#not-included)

The API documentation is a full guide, with a tested example for every type and
function.

## Quick start

```rust
use sokkel_markdown::{Kind, parse};

let tree = parse("# Moons\n\nThe *largest* is [Ganymede](/ganymede).\n")?;
assert_eq!(tree.children[0].kind, Kind::Heading { depth: 1 });
assert_eq!(tree.children[0].plain_text(), "Moons");
```

## The tree

The nodes and their fields are those of
[mdast](https://github.com/syntax-tree/mdast), which the JavaScript tools of
remark also use. Thus a server in Rust and a web page can have the same tree.

- `Node` has a `kind`, a `place` and its `children`.
- `Kind` has the data of the node, such as the address of a link.
- `Place` has the start and the end: the line, the column and the byte.
- `Node::each` visits all nodes. `Node::plain_text` gives the words without the
  marks.

A reference, `[words][label]`, and its definition, `[label]: url`, are both in
the tree.

## Options

| Option | Default | What it does |
|---|---|---|
| `tables` | true | Reads tables |
| `math` | false | Reads `$math$` and `$$` blocks |
| `frontmatter` | false | Reads the properties at the top, between `---` or `+++` |
| `max_depth` | 200 | The maximum depth of the tree |

## Text from other persons

The reader accepts each text, and it does not panic. Its time grows with the
length of the text, also for a text that somebody made to be slow. If the tree
is too deep, the result is `TooDeep`, and the program can show the text as it is.

HTML in the text is in the tree as it is. Before you put it in a page, remove
the parts that are not safe.

## Examples

- `cargo run --example tree -- FILE` prints the tree of a file.
- `cargo run --example headings -- FILE` prints the headings and the local links.

## Compared with other readers

- [markdown](https://docs.rs/markdown) gives the same type of tree. It is slow
  for text with many marks, because its time grows with the square of their
  number.
- [comrak](https://docs.rs/comrak) and
  [pulldown-cmark](https://docs.rs/pulldown-cmark) are as fast. They put the
  address of a definition in each link, and the definitions are not in the tree.
  Use one of them if you only need HTML.

## Tests

`tests/data` has texts and the trees that remark gives for them: the 652
examples of CommonMark 0.31.2, and 1,000 random texts. Its `README.md` says how
to make them again.

## Not included

- HTML and other output.
- Links between notes, tags, callouts and other additions. A program can find
  them in the words of the tree.
- The values of the properties. The reader gives their text.
