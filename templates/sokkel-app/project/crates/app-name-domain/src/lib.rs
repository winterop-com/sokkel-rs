//! The rules of App Name, with no I/O: no SQL, no HTTP and no clock.
//! Times and ids come in as arguments, and storage through the traits in
//! [`ports`], which the server implements over Postgres.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`note`] | A [`Note`], its [`Title`] and [`Text`], and why one is refused ([`NoteError`]) |
//! | [`ports`] | What the use cases need from outside: where notes are kept ([`ports::Notes`]) |
//! | [`use_cases`] | Writing a note, and reading an author's latest |
//!
//! Notes are the example: replace them with your own first resource, and
//! keep the shape. A rule goes here with its tests, never in a handler.
//!
//! # Example
//!
//! ```
//! use app_name_domain::{NoteError, Text, Title};
//!
//! assert_eq!(Title::parse("  Groceries ")?.as_str(), "Groceries");
//! assert_eq!(Title::parse(" "), Err(NoteError::BadTitle));
//! assert_eq!(Text::parse(&"a".repeat(Text::MAX + 1)), Err(NoteError::TooLong));
//! # Ok::<(), NoteError>(())
//! ```

#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::doc_markdown
)]

pub mod note;
pub mod ports;
pub mod use_cases;

pub use note::{AuthorId, Note, NoteError, NoteId, Text, Title};
