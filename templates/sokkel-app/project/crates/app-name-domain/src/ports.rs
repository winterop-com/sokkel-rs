//! What the use cases need from outside, as traits the server implements.

use std::future::Future;

use crate::note::{AuthorId, Note};

/// Storage failed: the cause, for the log. Never shown to a caller.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub struct StoreError(Box<dyn std::error::Error + Send + Sync>);

impl StoreError {
    /// A store error caused by `cause`.
    pub fn new(cause: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> StoreError {
        StoreError(cause.into())
    }
}

/// Where notes are kept.
pub trait Notes {
    /// Keep a new note.
    fn add(&mut self, note: &Note) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// An author's notes, newest first, at most `limit` of them.
    fn latest(
        &mut self,
        author: AuthorId,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<Note>, StoreError>> + Send;
}
