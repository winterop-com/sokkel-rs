# sokkel-highlight

Finds the parts of source code that get a color: comments, strings, numbers,
keywords, types, functions and more. The crate gives the parts and their kinds,
and the program selects the colors. It has no dependencies.

- [Quick start](#quick-start)
- [Languages](#languages)
- [Kinds](#kinds)
- [Damaged and large files](#damaged-and-large-files)
- [Examples](#examples)
- [Compared with syntect and tree-sitter](#compared-with-syntect-and-tree-sitter)
- [Not included](#not-included)

The API documentation is a full guide, with a tested example for every type and
function.

## Quick start

```rust
use sokkel_highlight::{Kind, Language, tokens};

let code = "let a = 1; // one";
let rust = Language::find("main.rs", code).unwrap();
let parts: Vec<_> = tokens(code, rust)
    .into_iter()
    .map(|token| (token.kind, &code[token.range]))
    .collect();
assert_eq!(
    parts,
    [
        (Kind::Keyword, "let"),
        (Kind::Number, "1"),
        (Kind::Comment, "// one"),
    ]
);
```

## Languages

- **Programming languages:** Rust, TypeScript, JavaScript, Python, Go, Swift,
  Kotlin, Java, C, C#, Dart, Scala, Zig, PHP, Ruby, Lua, SQL and Shell. C
  includes C++ and Objective-C.
- **Files for builds:** Dockerfile, Makefile and Just.
- **Formats:** JSON, YAML, TOML, HCL, CSS, SCSS and Protobuf.

`Language::find` uses the name of the file, and then the program in the first
line of a script. `Language::named` finds a language by its name in a Markdown
file. `Language::all` lists them.

## Kinds

| Kind | Example |
|---|---|
| `Comment` | `// one` |
| `String` | `"text"`, `'a'`, `/[a-z]+/` |
| `Number` | `2.5` |
| `Keyword` | `if` |
| `Constant` | `true`, `MAX_SIZE` |
| `Type` | `Vec`, `[package]` |
| `Function` | `print` in `print(1)`, `vec!` |
| `Key` | `name` in `name: moon` |
| `Attribute` | `#[test]`, `@cache`, `#include` |
| `Variable` | `$HOME` |

## Damaged and large files

The reader always gets to the end of the text, also if a string or a comment has
no end. A test gives each language more than 20,000 texts with such errors.

The time grows with the length of the text. Set a maximum length in your
program, and call `tokens` on a background thread.

## Examples

- `cargo run --example print -- FILE` prints a file in colors in the terminal.
- `cargo run --example count -- FILE` tells how much of a file is comments,
  strings and keywords. Without a file, it lists the languages.

## Compared with syntect and tree-sitter

[syntect](https://docs.rs/syntect) reads the grammars of an editor, and
[tree-sitter](https://docs.rs/tree-sitter) parses the code with a grammar for
each language. They find more, and they are correct in more special cases. They
are also much larger. Use this crate if a preview with good colors is
sufficient, and the size of the program is important.

## Not included

- Colors, themes and HTML.
- HTML, XML and Markdown.
- The meaning of a name. If a name starts with a capital letter, it is a type in
  most languages.
