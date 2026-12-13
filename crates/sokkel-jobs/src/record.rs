//! Jobs as stored: their state and their row.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::Row;
use sqlx::postgres::PgRow;
use uuid::Uuid;

/// Where a job is in its life.
///
/// ```text
/// queued -> running -> done
///   ^         |
///   +---------+  (failed, attempts left: queued again after a backoff)
///             |
///             +-> failed     (no attempts left, or the handler gave up)
/// queued or running -> cancelled   (by `admin::cancel`)
/// ```
///
/// ```
/// use sokkel_jobs::State;
///
/// assert_eq!(State::Failed.as_str(), "failed");
/// assert_eq!("running".parse::<State>(), Ok(State::Running));
/// assert!(State::Done.is_finished());
/// assert!(!State::Queued.is_finished());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Waiting for its `run_at` and a free worker.
    Queued,
    /// Claimed by a worker, which holds its lease.
    Running,
    /// Its handler succeeded.
    Done,
    /// It ran out of attempts, or its handler gave up. Kept for
    /// inspection, and can be retried with
    /// [`admin::retry`](crate::admin::retry).
    Failed,
    /// Cancelled before it finished.
    Cancelled,
}

impl State {
    /// Every state, in the order of a job's life.
    pub const ALL: [State; 5] = [
        State::Queued,
        State::Running,
        State::Done,
        State::Failed,
        State::Cancelled,
    ];

    /// The state as stored in the `state` column.
    ///
    /// ```
    /// assert_eq!(sokkel_jobs::State::Cancelled.as_str(), "cancelled");
    /// ```
    pub fn as_str(self) -> &'static str {
        match self {
            State::Queued => "queued",
            State::Running => "running",
            State::Done => "done",
            State::Failed => "failed",
            State::Cancelled => "cancelled",
        }
    }

    /// Whether the job will not run again by itself: done, failed or
    /// cancelled.
    ///
    /// ```
    /// assert!(sokkel_jobs::State::Cancelled.is_finished());
    /// ```
    pub fn is_finished(self) -> bool {
        matches!(self, State::Done | State::Failed | State::Cancelled)
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The text was not one of the states.
///
/// ```
/// assert!("paused".parse::<sokkel_jobs::State>().is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownState(pub String);

impl fmt::Display for UnknownState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown job state `{}`", self.0)
    }
}

impl std::error::Error for UnknownState {}

impl FromStr for State {
    type Err = UnknownState;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        State::ALL
            .into_iter()
            .find(|state| state.as_str() == s)
            .ok_or_else(|| UnknownState(s.to_owned()))
    }
}

/// A job as stored, for inspection: what [`admin::list`](crate::admin::list)
/// and [`admin::get`](crate::admin::get) return.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_jobs::doc_support::with_database(|pool| async move {
/// use serde::{Deserialize, Serialize};
/// use sokkel_jobs::{Job, JobContext, JobError, State, admin};
///
/// #[derive(Serialize, Deserialize)]
/// struct Resize { image: u64 }
///
/// impl Job for Resize {
///     const KIND: &'static str = "resize";
///     type State = ();
///     async fn run(self, _cx: JobContext<()>) -> Result<(), JobError> { Ok(()) }
/// }
///
/// let id = sokkel_jobs::enqueue(&pool, Resize { image: 7 }).await?.id();
/// let job = admin::get(&pool, id).await?.expect("just enqueued");
/// assert_eq!(job.kind, "resize");
/// assert_eq!(job.state, State::Queued);
/// assert_eq!(job.attempts, 0);
/// assert_eq!(job.payload_as::<Resize>()?.image, 7);
/// # Ok(()) }).await }
/// ```
#[derive(Debug, Clone, Serialize)]
#[non_exhaustive]
pub struct JobRecord {
    /// The job's id, a UUID v7: ids sort by creation time.
    pub id: Uuid,
    /// The queue it waits in.
    pub queue: String,
    /// What it is: [`Job::KIND`](crate::Job::KIND).
    pub kind: String,
    /// Its payload, as JSON.
    pub payload: serde_json::Value,
    /// Higher runs first among due jobs.
    pub priority: i32,
    /// Where it is in its life.
    pub state: State,
    /// Not run before this time.
    pub run_at: DateTime<Utc>,
    /// Attempts started so far, the one running included.
    pub attempts: i32,
    /// How many attempts it gets before it fails.
    pub max_attempts: i32,
    /// What went wrong the last time it failed.
    pub last_error: Option<String>,
    /// Its de-duplication key, if it has one.
    pub unique_key: Option<String>,
    /// The worker holding its lease, while it runs.
    pub locked_by: Option<String>,
    /// When its lease runs out, while it runs.
    pub locked_until: Option<DateTime<Utc>>,
    /// When it was enqueued.
    pub created_at: DateTime<Utc>,
    /// When its row last changed.
    pub updated_at: DateTime<Utc>,
    /// When its latest attempt started.
    pub started_at: Option<DateTime<Utc>>,
    /// When it finished: done, failed or cancelled.
    pub finished_at: Option<DateTime<Utc>>,
}

impl JobRecord {
    /// The payload read back as a job's type.
    pub fn payload_as<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        T::deserialize(&self.payload)
    }

    pub(crate) const COLUMNS: &'static str = "id, queue, kind, payload, priority, state, run_at, \
        attempts, max_attempts, last_error, unique_key, locked_by, locked_until, created_at, \
        updated_at, started_at, finished_at";

    pub(crate) fn from_row(row: &PgRow) -> Result<Self, sqlx::Error> {
        let state: String = row.try_get("state")?;
        Ok(JobRecord {
            id: row.try_get("id")?,
            queue: row.try_get("queue")?,
            kind: row.try_get("kind")?,
            payload: row.try_get("payload")?,
            priority: row.try_get("priority")?,
            state: state.parse().map_err(|e| sqlx::Error::ColumnDecode {
                index: "state".into(),
                source: Box::new(e),
            })?,
            run_at: row.try_get("run_at")?,
            attempts: row.try_get("attempts")?,
            max_attempts: row.try_get("max_attempts")?,
            last_error: row.try_get("last_error")?,
            unique_key: row.try_get("unique_key")?,
            locked_by: row.try_get("locked_by")?,
            locked_until: row.try_get("locked_until")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
            started_at: row.try_get("started_at")?,
            finished_at: row.try_get("finished_at")?,
        })
    }
}
