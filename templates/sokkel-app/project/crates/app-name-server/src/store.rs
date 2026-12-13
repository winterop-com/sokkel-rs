//! The Postgres adapter: the domain's ports over the database. Every query
//! the server runs is here or in `sokkel-accounts`, runtime-checked
//! (`sqlx::query*`), and tested over a real database in `tests/`.

use app_name_domain::ports::{Notes, StoreError};
use app_name_domain::{AuthorId, Note, NoteId, Text, Title};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

/// Notes in the `notes` table.
pub struct PgNotes<'a> {
    db: &'a PgPool,
}

impl<'a> PgNotes<'a> {
    /// Notes in `db`.
    pub fn new(db: &'a PgPool) -> PgNotes<'a> {
        PgNotes { db }
    }
}

impl Notes for PgNotes<'_> {
    async fn add(&mut self, note: &Note) -> Result<(), StoreError> {
        sqlx::query(
            "insert into notes (id, account_id, title, text, written_at) values ($1, $2, $3, $4, $5)",
        )
        .bind(note.id.0)
        .bind(note.author.0)
        .bind(note.title.as_str())
        .bind(note.text.as_str())
        .bind(note.written_at)
        .execute(self.db)
        .await
        .map_err(StoreError::new)?;
        Ok(())
    }

    async fn latest(&mut self, author: AuthorId, limit: u32) -> Result<Vec<Note>, StoreError> {
        let rows: Vec<(Uuid, String, String, DateTime<Utc>)> = sqlx::query_as(
            "select id, title, text, written_at from notes where account_id = $1 \
             order by written_at desc, id desc limit $2",
        )
        .bind(author.0)
        .bind(i64::from(limit))
        .fetch_all(self.db)
        .await
        .map_err(StoreError::new)?;
        rows.into_iter()
            .map(|(id, title, text, written_at)| {
                Ok(Note {
                    id: NoteId(id),
                    author,
                    title: Title::parse(&title).map_err(StoreError::new)?,
                    text: Text::parse(&text).map_err(StoreError::new)?,
                    written_at,
                })
            })
            .collect()
    }
}
