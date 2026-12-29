//! Finds the parts of source code that get a color: comments, strings,
//! numbers, keywords, types, functions and more, in 28 languages and
//! formats.
//!
//! The crate gives the parts and their kinds. It does not give colors, and
//! it makes no HTML. The program selects a color for each [`Kind`], for
//! example from its theme. The crate has no dependencies.
//!
//! Contents:
//!
//! - [Quick start](#quick-start)
//! - [Finding the language](#finding-the-language)
//! - [Tokens](#tokens)
//! - [Damaged and large files](#damaged-and-large-files)
//! - [Limits](#limits)
//!
//! Runnable programs are in the crate's `examples/` directory. Run
//! `cargo run --example print -- FILE`, or the same command for `count`.
//!
//! # Quick start
//!
//! ```
//! use sokkel_highlight::{Kind, Language, tokens};
//!
//! let code = "let a = 1; // one";
//! let rust = Language::find("main.rs", code).ok_or("no language")?;
//! let parts: Vec<_> = tokens(code, rust)
//!     .into_iter()
//!     .map(|token| (token.kind, &code[token.range]))
//!     .collect();
//! assert_eq!(
//!     parts,
//!     [
//!         (Kind::Keyword, "let"),
//!         (Kind::Number, "1"),
//!         (Kind::Comment, "// one"),
//!     ]
//! );
//! # Ok::<(), &str>(())
//! ```
//!
//! # Finding the language
//!
//! [`Language::find`] uses the name of the file. If the name does not tell
//! the language, it uses the program in the first line of a script.
//! [`Language::named`] finds a language by its name, for example for a
//! block of code in a Markdown file. [`Language::all`] lists every
//! language.
//!
//! ```
//! use sokkel_highlight::Language;
//!
//! let name = |file, text| Language::find(file, text).map(|language| language.name);
//! assert_eq!(name("Dockerfile.dev", ""), Some("Dockerfile"));
//! assert_eq!(name("run", "#!/usr/bin/env python3\n"), Some("Python"));
//! assert_eq!(name("LICENSE", "The MIT License\n"), None);
//! ```
//!
//! # Tokens
//!
//! [`tokens`] gives the parts in the sequence of the text. They do not
//! overlap, and the start and the end of each range are at the boundary of
//! a character. Text between two tokens, for example spaces and most
//! names, has the usual color.
//!
//! To show only some lines of a file, find the tokens of the text from the
//! start of the file. A comment or a string can start many lines before
//! the first line that shows.
//!
//! # Damaged and large files
//!
//! [`tokens`] always gets to the end of the text, also if a string or a
//! comment has no end. A string on one line then stops at the end of the
//! line. It does not panic for a damaged file.
//!
//! The time grows with the length of the text. Set a maximum length for the
//! text in your program, and call [`tokens`] on a background thread.
//!
//! # Limits
//!
//! The reader is not a parser. It does not know what a name refers to, and
//! it does not look into the values in a template string. If a name starts
//! with a capital letter, it is a type in most languages. HTML, XML and
//! Markdown are not included.

#![warn(missing_docs)]

mod language;
mod token;

pub use language::Language;
pub use token::{Kind, Token, tokens};
