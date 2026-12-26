//! Inspect and control jobs: list, retry, cancel, purge, and the recurring
//! schedules.
//!
//! Every function takes an executor: `&PgPool`, `&mut PgConnection` or
//! `&mut *tx`. Thus the action of an operator can share a transaction with
//! its audit record.
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
//! # sokkel_jobs::doc_support::with_database(|pool| async move {
//! use sokkel_jobs::{State, admin};
//! use std::time::Duration;
//!
//! // What failed in the mail queue, newest first.
//! let failed = admin::list(&pool, &admin::Filter::new().state(State::Failed).queue("mail")).await?;
//! for job in &failed {
//!     println!("{} {} {:?}", job.id, job.kind, job.last_error);
//!     admin::retry(&pool, job.id).await?;
//! }
//!
//! // Housekeeping: forget jobs done more than a week ago.
//! let purged = admin::purge(&pool, State::Done, Duration::from_secs(7 * 24 * 3600)).await?;
//! assert_eq!(purged, 0);
//! # Ok(()) }).await }
//! ```

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgExecutor, Row};
use uuid::Uuid;

use crate::{Error, JobRecord, State};

/// Which jobs [`list`] returns. Every condition is optional. The default
/// is the newest 100 jobs.
///
/// ```
/// use sokkel_jobs::{State, admin::Filter};
///
/// let filter = Filter::new().state(State::Queued).kind("resize").limit(20);
/// # let _ = filter;
/// ```
#[derive(Debug, Clone)]
pub struct Filter {
    state: Option<State>,
    queue: Option<String>,
    kind: Option<String>,
    limit: i64,
    offset: i64,
}

impl Default for Filter {
    fn default() -> Self {
        Filter::new()
    }
}

impl Filter {
    /// Any job, the newest 100.
    pub fn new() -> Filter {
        Filter {
            state: None,
            queue: None,
            kind: None,
            limit: 100,
            offset: 0,
        }
    }

    /// Only jobs in this state.
    pub fn state(mut self, state: State) -> Self {
        self.state = Some(state);
        self
    }

    /// Only jobs in this queue.
    pub fn queue(mut self, queue: impl Into<String>) -> Self {
        self.queue = Some(queue.into());
        self
    }

    /// Only jobs of this kind.
    pub fn kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }

    /// At most this many.
    pub fn limit(mut self, limit: i64) -> Self {
        self.limit = limit.max(0);
        self
    }

    /// Skip this many first, for paging.
    pub fn offset(mut self, offset: i64) -> Self {
        self.offset = offset.max(0);
        self
    }
}

/// Jobs that match the filter, newest first.
pub async fn list<'c>(
    executor: impl PgExecutor<'c>,
    filter: &Filter,
) -> Result<Vec<JobRecord>, Error> {
    let sql = format!(
        "SELECT {} FROM sokkel_jobs
         WHERE ($1::text IS NULL OR state = $1)
           AND ($2::text IS NULL OR queue = $2)
           AND ($3::text IS NULL OR kind = $3)
         ORDER BY id DESC
         LIMIT $4 OFFSET $5",
        JobRecord::COLUMNS
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(filter.state.map(State::as_str))
        .bind(&filter.queue)
        .bind(&filter.kind)
        .bind(filter.limit)
        .bind(filter.offset)
        .fetch_all(executor)
        .await?;
    Ok(rows
        .iter()
        .map(JobRecord::from_row)
        .collect::<Result<_, _>>()?)
}

/// One job, if it exists.
pub async fn get<'c>(executor: impl PgExecutor<'c>, id: Uuid) -> Result<Option<JobRecord>, Error> {
    let sql = format!(
        "SELECT {} FROM sokkel_jobs WHERE id = $1",
        JobRecord::COLUMNS
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(executor)
        .await?;
    Ok(row.as_ref().map(JobRecord::from_row).transpose()?)
}

/// Queue a failed or cancelled job again, due now. Its attempts count from
/// zero. Its last error is kept until it next fails.
///
/// Returns `false` when the job does not exist, or is not failed or
/// cancelled. If another queued or running job of its kind now holds its
/// unique key, it fails with a database error (a unique violation).
pub async fn retry<'c>(executor: impl PgExecutor<'c>, id: Uuid) -> Result<bool, Error> {
    let retried = sqlx::query(
        "UPDATE sokkel_jobs
         SET state = 'queued', attempts = 0, run_at = now(), finished_at = NULL,
             updated_at = now()
         WHERE id = $1 AND state IN ('failed', 'cancelled')",
    )
    .bind(id)
    .execute(executor)
    .await?;
    Ok(retried.rows_affected() == 1)
}

/// Cancel a queued or running job. The worker of a running job knows of it
/// when it next renews the lease (within a third of the lease). The
/// handler then sees
/// [`JobContext::is_stopping`](crate::JobContext::is_stopping), and what
/// it returns is not recorded.
///
/// Returns `false` when the job does not exist or has finished.
pub async fn cancel<'c>(executor: impl PgExecutor<'c>, id: Uuid) -> Result<bool, Error> {
    let cancelled = sqlx::query(
        "UPDATE sokkel_jobs
         SET state = 'cancelled', finished_at = now(), updated_at = now(),
             locked_by = NULL, locked_until = NULL, lease_id = NULL
         WHERE id = $1 AND state IN ('queued', 'running')",
    )
    .bind(id)
    .execute(executor)
    .await?;
    Ok(cancelled.rows_affected() == 1)
}

/// Delete jobs in a finished state (done, failed or cancelled) that
/// finished more than `older_than` ago, and return how many. Queued and
/// running jobs are never purged. If you give one of those states, nothing
/// is deleted.
pub async fn purge<'c>(
    executor: impl PgExecutor<'c>,
    state: State,
    older_than: Duration,
) -> Result<u64, Error> {
    if !state.is_finished() {
        return Ok(0);
    }
    let purged =
        sqlx::query("DELETE FROM sokkel_jobs WHERE state = $1 AND finished_at < now() - $2")
            .bind(state.as_str())
            .bind(crate::store::interval(older_than))
            .execute(executor)
            .await?;
    Ok(purged.rows_affected())
}

/// How many jobs one queue has in one state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Count {
    /// The queue.
    pub queue: String,
    /// The state.
    pub state: State,
    /// How many jobs.
    pub jobs: i64,
}

/// How many jobs each queue has in each state, for a dashboard or a
/// gauge. States with no jobs are left out.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_jobs::doc_support::with_database(|pool| async move {
/// for count in sokkel_jobs::admin::counts(&pool).await? {
///     println!("{} {}: {}", count.queue, count.state, count.jobs);
/// }
/// # Ok(()) }).await }
/// ```
pub async fn counts<'c>(executor: impl PgExecutor<'c>) -> Result<Vec<Count>, Error> {
    let rows = sqlx::query(
        "SELECT queue, state, count(*) AS jobs FROM sokkel_jobs
         GROUP BY queue, state ORDER BY queue, state",
    )
    .fetch_all(executor)
    .await?;
    rows.iter()
        .map(|row| {
            let state: String = row.try_get("state")?;
            Ok(Count {
                queue: row.try_get("queue")?,
                state: state.parse().map_err(|e| sqlx::Error::ColumnDecode {
                    index: "state".into(),
                    source: Box::new(e),
                })?,
                jobs: row.try_get("jobs")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Error::from)
}

/// A recurring job as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ScheduleRecord {
    /// The name that it was declared with.
    pub name: String,
    /// Its timing, as [`Schedule`](crate::Schedule) writes it.
    pub spec: String,
    /// The kind of job that it enqueues.
    pub kind: String,
    /// The queue that the jobs go to.
    pub queue: String,
    /// When it next enqueues a job.
    pub next_run_at: DateTime<Utc>,
}

/// Every recurring job, by name.
pub async fn schedules<'c>(executor: impl PgExecutor<'c>) -> Result<Vec<ScheduleRecord>, Error> {
    let rows = sqlx::query(
        "SELECT name, spec, kind, queue, next_run_at FROM sokkel_jobs_schedules ORDER BY name",
    )
    .fetch_all(executor)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(ScheduleRecord {
                name: row.try_get("name")?,
                spec: row.try_get("spec")?,
                kind: row.try_get("kind")?,
                queue: row.try_get("queue")?,
                next_run_at: row.try_get("next_run_at")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Error::from)
}

/// Remove a recurring job, so that no worker enqueues it again. Jobs that
/// it already enqueued stay.
///
/// Remove it from the code first. A worker that still declares it (with
/// [`Worker::schedule`](crate::Worker::schedule)) writes it back when it
/// starts.
///
/// Returns `false` when there is no schedule with that name.
pub async fn unschedule<'c>(executor: impl PgExecutor<'c>, name: &str) -> Result<bool, Error> {
    let removed = sqlx::query("DELETE FROM sokkel_jobs_schedules WHERE name = $1")
        .bind(name)
        .execute(executor)
        .await?;
    Ok(removed.rows_affected() == 1)
}
