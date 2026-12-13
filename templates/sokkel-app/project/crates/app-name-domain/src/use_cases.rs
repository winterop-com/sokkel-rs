//! What can be done with notes. Each use case checks the rules, then
//! loads and saves through [`ports`](crate::ports).

use chrono::{DateTime, Utc};

use crate::note::{AuthorId, Note, NoteError, NoteId, Text, Title};
use crate::ports::{Notes, StoreError};

/// The most notes [`latest`] gives at once.
pub const LATEST_MAX: u32 = 100;

/// Why a use case did not do what was asked: a rule refused it, or the
/// store failed.
#[derive(Debug, thiserror::Error)]
pub enum Failure {
    /// A rule refused it.
    #[error(transparent)]
    Refused(#[from] NoteError),
    /// The store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// A note as an author asks for it.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    /// The title, as typed.
    pub title: String,
    /// The text, as typed.
    pub text: String,
}

/// Write a note for `author` from `draft`, with the id and time the
/// server gives it.
pub async fn write(
    notes: &mut impl Notes,
    author: AuthorId,
    id: NoteId,
    now: DateTime<Utc>,
    draft: &Draft,
) -> Result<Note, Failure> {
    let note = Note {
        id,
        author,
        title: Title::parse(&draft.title)?,
        text: Text::parse(&draft.text)?,
        written_at: now,
    };
    notes.add(&note).await?;
    Ok(note)
}

/// An author's latest notes, newest first: `limit` of them, kept between
/// 1 and [`LATEST_MAX`].
pub async fn latest(
    notes: &mut impl Notes,
    author: AuthorId,
    limit: u32,
) -> Result<Vec<Note>, Failure> {
    Ok(notes.latest(author, limit.clamp(1, LATEST_MAX)).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    /// Notes kept in memory.
    #[derive(Default)]
    struct Memory(Vec<Note>);

    impl Notes for Memory {
        fn add(&mut self, note: &Note) -> impl Future<Output = Result<(), StoreError>> + Send {
            self.0.push(note.clone());
            std::future::ready(Ok(()))
        }

        fn latest(
            &mut self,
            author: AuthorId,
            limit: u32,
        ) -> impl Future<Output = Result<Vec<Note>, StoreError>> + Send {
            let mut mine: Vec<Note> = self
                .0
                .iter()
                .filter(|n| n.author == author)
                .cloned()
                .collect();
            mine.sort_by_key(|n| std::cmp::Reverse(n.written_at));
            mine.truncate(limit as usize);
            std::future::ready(Ok(mine))
        }
    }

    fn draft(title: &str) -> Draft {
        Draft {
            title: title.into(),
            text: String::new(),
        }
    }

    #[tokio::test]
    async fn a_note_is_kept_with_its_title_trimmed() {
        let mut notes = Memory::default();
        let ada = AuthorId(Uuid::from_u128(1));
        let note = write(
            &mut notes,
            ada,
            NoteId(Uuid::from_u128(7)),
            DateTime::UNIX_EPOCH,
            &draft("  Ideas "),
        )
        .await
        .unwrap();
        assert_eq!(note.title.as_str(), "Ideas");
        assert_eq!(notes.0, [note]);
    }

    #[tokio::test]
    async fn a_refused_note_is_not_kept() {
        let mut notes = Memory::default();
        let refused = write(
            &mut notes,
            AuthorId(Uuid::from_u128(1)),
            NoteId(Uuid::from_u128(7)),
            DateTime::UNIX_EPOCH,
            &draft(""),
        )
        .await;
        assert!(matches!(refused, Err(Failure::Refused(NoteError::BadTitle))));
        assert_eq!(notes.0.len(), 0);
    }

    #[tokio::test]
    async fn the_latest_are_an_authors_own_newest_first_and_at_least_one() {
        let mut notes = Memory::default();
        let (ada, bo) = (AuthorId(Uuid::from_u128(1)), AuthorId(Uuid::from_u128(2)));
        for (i, author) in [(0_u8, ada), (1, bo), (2, ada)] {
            let at = DateTime::UNIX_EPOCH + chrono::TimeDelta::seconds(i64::from(i));
            let id = NoteId(Uuid::from_u128(u128::from(i)));
            write(&mut notes, author, id, at, &draft(&format!("note {i}")))
                .await
                .unwrap();
        }
        let titles = |list: Vec<Note>| {
            list.iter()
                .map(|n| n.title.as_str().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles(latest(&mut notes, ada, 10).await.unwrap()),
            ["note 2", "note 0"]
        );
        assert_eq!(
            titles(latest(&mut notes, ada, 0).await.unwrap()),
            ["note 2"]
        );
    }
}
