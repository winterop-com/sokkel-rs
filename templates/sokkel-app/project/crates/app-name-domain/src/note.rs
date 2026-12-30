//! A note: a title, some text, who wrote it and when.

use chrono::{DateTime, Utc};
use uuid::Uuid;

/// A note's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NoteId(pub Uuid);

/// The account that wrote a note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AuthorId(pub Uuid);

/// Why a note is refused. The message is the one the API sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NoteError {
    /// The title is empty, or longer than [`Title::MAX`].
    #[error("A title is 1 to 120 characters.")]
    BadTitle,
    /// The text is longer than [`Text::MAX`].
    #[error("A note's text is at most 2000 characters.")]
    TooLong,
    /// The title or the text has the character U+0000, which the database
    /// cannot keep.
    #[error("A note cannot have the character U+0000.")]
    BadCharacter,
}

/// `text`, trimmed, or [`NoteError::BadCharacter`] if it has a U+0000.
fn trimmed(text: &str) -> Result<&str, NoteError> {
    if text.contains('\0') {
        return Err(NoteError::BadCharacter);
    }
    Ok(text.trim())
}

/// A note's title: 1 to [`Title::MAX`] characters, trimmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Title(String);

impl Title {
    /// The most characters a title has.
    pub const MAX: usize = 120;

    /// The title in `text`, trimmed, or [`NoteError::BadTitle`] or
    /// [`NoteError::BadCharacter`].
    ///
    /// ```
    /// use app_name_domain::Title;
    ///
    /// assert!(Title::parse("Ideas").is_ok());
    /// assert!(Title::parse(&"x".repeat(121)).is_err());
    /// assert!(Title::parse("a\0").is_err());
    /// ```
    pub fn parse(text: &str) -> Result<Title, NoteError> {
        let text = trimmed(text)?;
        let length = text.chars().count();
        if length == 0 || length > Title::MAX {
            return Err(NoteError::BadTitle);
        }
        Ok(Title(text.to_owned()))
    }

    /// The title.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A note's text: at most [`Text::MAX`] characters, trimmed; it may be
/// empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text(String);

impl Text {
    /// The most characters a note's text has.
    pub const MAX: usize = 2000;

    /// The text in `text`, trimmed, or [`NoteError::TooLong`] or
    /// [`NoteError::BadCharacter`].
    ///
    /// ```
    /// use app_name_domain::Text;
    ///
    /// assert_eq!(Text::parse("  milk, eggs ")?.as_str(), "milk, eggs");
    /// assert!(Text::parse("").is_ok());
    /// assert!(Text::parse("a\0").is_err());
    /// # Ok::<(), app_name_domain::NoteError>(())
    /// ```
    pub fn parse(text: &str) -> Result<Text, NoteError> {
        let text = trimmed(text)?;
        if text.chars().count() > Text::MAX {
            return Err(NoteError::TooLong);
        }
        Ok(Text(text.to_owned()))
    }

    /// The text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A note as it is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// Its id.
    pub id: NoteId,
    /// Who wrote it.
    pub author: AuthorId,
    /// Its title.
    pub title: Title,
    /// Its text.
    pub text: Text,
    /// When it was written.
    pub written_at: DateTime<Utc>,
}
