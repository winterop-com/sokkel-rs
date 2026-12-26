//! Putting jobs in the queue, inside the caller's own transaction.

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::{Acquire, PgConnection, Postgres, Row};
use uuid::Uuid;

use crate::{Error, Job};

/// What an enqueue did.
///
/// ```
/// use sokkel_jobs::Enqueued;
///
/// let id = uuid::Uuid::now_v7();
/// assert_eq!(Enqueued::New(id).id(), id);
/// assert!(Enqueued::Duplicate(id).is_duplicate());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    /// A new job, with its id.
    New(Uuid),
    /// Nothing was added: a queued or running job of the same kind holds
    /// the same unique key. This is the id of that job.
    Duplicate(Uuid),
}

impl Enqueued {
    /// The id of the job that will do the work: the new one, or the one
    /// that was already there.
    pub fn id(self) -> Uuid {
        match self {
            Enqueued::New(id) | Enqueued::Duplicate(id) => id,
        }
    }

    /// Whether an existing job was found and nothing was added.
    pub fn is_duplicate(self) -> bool {
        matches!(self, Enqueued::Duplicate(_))
    }
}

/// Enqueue a job with the defaults of its kind, to run when a worker is
/// free. It is a short form of
/// [`Enqueue::new(job).execute(conn)`](Enqueue::execute).
///
/// `conn` is anything that sqlx can take a connection from: `&mut *tx` (or
/// `&mut tx`) for the caller's open transaction, `&mut PgConnection`, or
/// `&PgPool` for a statement on its own.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_jobs::doc_support::with_database(|pool| async move {
/// use serde::{Deserialize, Serialize};
/// use sokkel_jobs::{Job, JobContext, JobError};
///
/// #[derive(Serialize, Deserialize)]
/// struct Welcome { account: i64 }
///
/// impl Job for Welcome {
///     const KIND: &'static str = "welcome";
///     type State = ();
///     async fn run(self, _cx: JobContext<()>) -> Result<(), JobError> { Ok(()) }
/// }
///
/// sqlx::query("CREATE TABLE accounts (id bigint PRIMARY KEY)").execute(&pool).await?;
///
/// // The account and its welcome job commit together.
/// let mut tx = pool.begin().await?;
/// sqlx::query("INSERT INTO accounts (id) VALUES (1)").execute(&mut *tx).await?;
/// sokkel_jobs::enqueue(&mut *tx, Welcome { account: 1 }).await?;
/// tx.commit().await?;
///
/// // A rolled back transaction leaves neither.
/// let mut tx = pool.begin().await?;
/// sqlx::query("INSERT INTO accounts (id) VALUES (2)").execute(&mut *tx).await?;
/// sokkel_jobs::enqueue(&mut *tx, Welcome { account: 2 }).await?;
/// tx.rollback().await?;
///
/// let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM sokkel_jobs").fetch_one(&pool).await?;
/// assert_eq!(jobs, 1);
/// # Ok(()) }).await }
/// ```
pub async fn enqueue<'c, J, A>(conn: A, job: J) -> Result<Enqueued, Error>
where
    J: Job,
    A: Acquire<'c, Database = Postgres>,
{
    Enqueue::new(job).execute(conn).await
}

/// Enqueue `job` on a connection, such as the caller's open transaction
/// (`&mut *tx`), with the defaults of the kind. It is [`enqueue`] for a
/// future that must be `Send`.
///
/// [`enqueue`] is generic over sqlx's `Acquire`. When the connection is a
/// borrowed one, the compiler cannot prove that its future is `Send`
/// ("implementation of `Acquire` is not general enough"). Thus a web
/// handler or a spawned task that enqueues in its transaction does not
/// compile with it. This function takes the connection itself, and its
/// future is `Send`.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_jobs::doc_support::with_database(|pool| async move {
/// # use serde::{Deserialize, Serialize};
/// # use sokkel_jobs::{Job, JobContext, JobError};
/// # #[derive(Serialize, Deserialize)]
/// # struct Welcome { account: i64 }
/// # impl Job for Welcome {
/// #     const KIND: &'static str = "welcome";
/// #     type State = ();
/// #     async fn run(self, _cx: JobContext<()>) -> Result<(), JobError> { Ok(()) }
/// # }
/// // A task that enqueues in its own transaction: its future must be `Send`.
/// let task = tokio::spawn(async move {
///     let mut tx = pool.begin().await?;
///     sokkel_jobs::enqueue_on(&mut tx, Welcome { account: 1 }).await?;
///     tx.commit().await?;
///     Ok::<_, sokkel_jobs::Error>(())
/// });
/// task.await??;
/// # Ok(()) }).await }
/// ```
pub async fn enqueue_on<J: Job>(conn: &mut PgConnection, job: J) -> Result<Enqueued, Error> {
    Enqueue::new(job).execute_on(conn).await
}

/// A job to enqueue, with its options: when to run, a unique key, another
/// queue, priority, attempts. The default of each option is the constant
/// of the kind.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_jobs::doc_support::with_database(|pool| async move {
/// use serde::{Deserialize, Serialize};
/// use sokkel_jobs::{Enqueue, Job, JobContext, JobError, admin};
/// use std::time::Duration;
///
/// #[derive(Serialize, Deserialize)]
/// struct Remind { order: u64 }
///
/// impl Job for Remind {
///     const KIND: &'static str = "remind";
///     type State = ();
///     async fn run(self, _cx: JobContext<()>) -> Result<(), JobError> { Ok(()) }
/// }
///
/// let first = Enqueue::new(Remind { order: 42 })
///     .delay(Duration::from_secs(15 * 60))
///     .unique_key("remind:42")
///     .priority(10)
///     .max_attempts(3)
///     .execute(&pool)
///     .await?;
///
/// // Same kind and key while the first is still queued: nothing added.
/// let again = Enqueue::new(Remind { order: 42 }).unique_key("remind:42").execute(&pool).await?;
/// assert!(again.is_duplicate());
/// assert_eq!(again.id(), first.id());
///
/// let job = admin::get(&pool, first.id()).await?.expect("enqueued");
/// assert_eq!((job.priority, job.max_attempts), (10, 3));
/// assert!(job.run_at > job.created_at + chrono::Duration::minutes(14));
/// # Ok(()) }).await }
/// ```
#[derive(Debug, Clone)]
#[must_use = "a job is enqueued only by `execute`"]
pub struct Enqueue<J> {
    job: J,
    queue: Option<String>,
    priority: i32,
    max_attempts: i32,
    run_at: Option<DateTime<Utc>>,
    delay: Duration,
    unique_key: Option<String>,
}

impl<J: Job> Enqueue<J> {
    /// The job, with its kind's queue, priority and attempts, due now.
    pub fn new(job: J) -> Self {
        Enqueue {
            job,
            queue: None,
            priority: J::PRIORITY,
            max_attempts: J::MAX_ATTEMPTS,
            run_at: None,
            delay: Duration::ZERO,
            unique_key: None,
        }
    }

    /// Put it in this queue instead of [`Job::QUEUE`]. A worker must serve
    /// the queue and know the kind to run it.
    pub fn queue(mut self, queue: impl Into<String>) -> Self {
        self.queue = Some(queue.into());
        self
    }

    /// Higher runs first among jobs due in the same queue.
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// How many attempts it gets. At least one.
    pub fn max_attempts(mut self, max_attempts: i32) -> Self {
        self.max_attempts = max_attempts.max(1);
        self
    }

    /// Not before this time. The time is compared with the database's
    /// clock. If the clock of the caller is wrong by some seconds, the job
    /// runs that much too early or too late. [`delay`](Enqueue::delay)
    /// prevents that. Replaces a delay.
    pub fn run_at(mut self, at: DateTime<Utc>) -> Self {
        self.run_at = Some(at);
        self
    }

    /// Not before this long from now, by the database's clock (the start
    /// of the caller's transaction). Replaces a `run_at`.
    pub fn delay(mut self, delay: Duration) -> Self {
        self.run_at = None;
        self.delay = delay;
        self
    }

    /// Enqueue nothing if a queued or running job of the same kind has
    /// this key. [`execute`](Enqueue::execute) then returns the id of that
    /// job as [`Enqueued::Duplicate`]. After that job is done, failed or
    /// cancelled, the key is free again.
    pub fn unique_key(mut self, key: impl Into<String>) -> Self {
        self.unique_key = Some(key.into());
        self
    }

    /// Insert the job through `conn`.
    ///
    /// If `conn` is the caller's transaction, the job exists exactly when
    /// the transaction commits. This is the transactional outbox, with the
    /// job table as the outbox. `NOTIFY` wakes the workers at the commit.
    pub async fn execute<'c, A>(self, conn: A) -> Result<Enqueued, Error>
    where
        A: Acquire<'c, Database = Postgres>,
    {
        let mut conn = conn.acquire().await?;
        self.execute_on(&mut conn).await
    }

    /// Insert the job on a connection, such as the caller's open
    /// transaction (`&mut *tx`). It is [`execute`](Enqueue::execute) for a
    /// future that must be `Send`, such as that of a web handler or a
    /// spawned task (see [`enqueue_on`]).
    pub async fn execute_on(self, conn: &mut PgConnection) -> Result<Enqueued, Error> {
        let payload = serde_json::to_value(&self.job).map_err(|source| Error::Payload {
            kind: J::KIND.to_owned(),
            source,
        })?;
        let queue = self.queue.unwrap_or_else(|| J::QUEUE.to_owned());
        // When the key is held by a job another transaction committed
        // after this statement began, the insert does nothing and the
        // select does not see that job yet; running it again does.
        for _ in 0..5 {
            let row = sqlx::query(
                "WITH inserted AS (
                     INSERT INTO sokkel_jobs
                         (id, queue, kind, payload, priority, run_at, max_attempts, unique_key)
                     VALUES ($1, $2, $3, $4, $5, coalesce($6, now() + $7), $8, $9)
                     ON CONFLICT (kind, unique_key)
                         WHERE unique_key IS NOT NULL AND state IN ('queued', 'running')
                         DO NOTHING
                     RETURNING id
                 )
                 SELECT id, true AS new FROM inserted
                 UNION ALL
                 SELECT id, false AS new FROM sokkel_jobs
                 WHERE kind = $3 AND unique_key = $9 AND state IN ('queued', 'running')
                     AND NOT EXISTS (SELECT 1 FROM inserted)
                 LIMIT 1",
            )
            .bind(Uuid::now_v7())
            .bind(&queue)
            .bind(J::KIND)
            .bind(&payload)
            .bind(self.priority)
            .bind(self.run_at)
            .bind(crate::store::interval(self.delay))
            .bind(self.max_attempts)
            .bind(&self.unique_key)
            .fetch_optional(&mut *conn)
            .await?;
            if let Some(row) = row {
                let id: Uuid = row.try_get("id")?;
                return Ok(if row.try_get("new")? {
                    Enqueued::New(id)
                } else {
                    Enqueued::Duplicate(id)
                });
            }
        }
        Err(Error::Database(sqlx::Error::Protocol(format!(
            "enqueueing {}: the unique key {:?} kept changing hands",
            J::KIND,
            self.unique_key
        ))))
    }
}
