//! The crate's error type.

use std::fmt;

/// What can go wrong when enqueueing, running a worker or administering
/// jobs.
///
/// A failing job is not an `Error`: its handler returns a
/// [`JobError`](crate::JobError), and the worker records it on the job.
///
/// ```
/// use sokkel_jobs::{Error, Schedule};
///
/// let error = Schedule::cron("61 * * * *").unwrap_err();
/// assert!(matches!(error, Error::Schedule { .. }));
/// assert_eq!(
///     error.to_string(),
///     "invalid schedule `61 * * * *`: minute 61 is out of range 0-59"
/// );
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The database refused or could not be reached.
    Database(sqlx::Error),
    /// Applying the migrations failed.
    Migrate(sqlx::migrate::MigrateError),
    /// A job could not be turned into JSON.
    Payload {
        /// The job's kind.
        kind: String,
        /// Why serde refused it.
        source: serde_json::Error,
    },
    /// A schedule could not be read.
    Schedule {
        /// The schedule as written.
        spec: String,
        /// What is wrong with it.
        reason: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Database(e) => write!(f, "database: {e}"),
            Error::Migrate(e) => write!(f, "migrating the job tables: {e}"),
            Error::Payload { kind, source } => {
                write!(f, "a job of kind {kind} does not serialize: {source}")
            }
            Error::Schedule { spec, reason } => write!(f, "invalid schedule `{spec}`: {reason}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Database(e) => Some(e),
            Error::Migrate(e) => Some(e),
            Error::Payload { source, .. } => Some(source),
            Error::Schedule { .. } => None,
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Error::Database(e)
    }
}

impl From<sqlx::migrate::MigrateError> for Error {
    fn from(e: sqlx::migrate::MigrateError) -> Self {
        Error::Migrate(e)
    }
}
