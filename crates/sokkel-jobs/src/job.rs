//! Typed jobs: the trait a job implements, what its handler is given, and
//! how it says it failed.

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::{PgConnection, PgPool};
use tokio::sync::watch;
use uuid::Uuid;

use crate::{Error, store};

/// The queue that a job waits in, unless it names another.
pub const DEFAULT_QUEUE: &str = "default";

/// A kind of background work, and its payload.
///
/// The type that implements `Job` is the payload. It is stored as JSON
/// when the job is enqueued, and read back when a worker runs it. Its
/// [`KIND`](Job::KIND) names it in the table, so a worker knows which
/// handler to call. Do not change the kind after jobs of it exist.
///
/// [`run`](Job::run) is the handler. It gets the fields of the job by
/// value, and a [`JobContext`] with the worker's shared state, the pool
/// and the job's attempt. Return `Ok(())` when the work is done, or a
/// [`JobError`] to retry later or give up. `?` works on any error type,
/// and retries.
///
/// The constants have defaults. Override them per kind.
///
/// ```
/// use serde::{Deserialize, Serialize};
/// use sokkel_jobs::{Backoff, Job, JobContext, JobError};
/// use std::time::Duration;
///
/// /// The application's shared state, given to every handler.
/// #[derive(Clone)]
/// struct App {
///     mail_host: String,
/// }
///
/// /// Send the receipt for an order.
/// #[derive(Serialize, Deserialize)]
/// struct SendReceipt {
///     order: u64,
///     to: String,
/// }
///
/// impl Job for SendReceipt {
///     const KIND: &'static str = "send_receipt";
///     const QUEUE: &'static str = "mail";
///     const MAX_ATTEMPTS: i32 = 5;
///     const BACKOFF: Backoff = Backoff::exponential(Duration::from_secs(10), Duration::from_secs(600));
///     type State = App;
///
///     async fn run(self, cx: JobContext<App>) -> Result<(), JobError> {
///         if self.to.is_empty() {
///             // Retrying will not help.
///             return Err(JobError::give_up("no address"));
///         }
///         println!("sending receipt {} to {} via {}", self.order, self.to, cx.state().mail_host);
///         Ok(())
///     }
/// }
/// ```
pub trait Job: Serialize + DeserializeOwned + Send + 'static {
    /// The name of the kind, stored with each job. It must be unique among
    /// the kinds of one database.
    const KIND: &'static str;
    /// The queue for jobs of this kind, unless
    /// [`Enqueue::queue`](crate::Enqueue::queue) gives another.
    const QUEUE: &'static str = DEFAULT_QUEUE;
    /// How many attempts a job gets before it is marked failed. At least
    /// one.
    const MAX_ATTEMPTS: i32 = 20;
    /// Higher runs first among jobs that are due in the same queue.
    const PRIORITY: i32 = 0;
    /// How long to wait before each retry.
    const BACKOFF: Backoff = Backoff::DEFAULT;

    /// What the worker gives every handler: the application's shared state
    /// (a pool, clients, settings). A worker serves one state type. Thus
    /// every kind that it registers names the same one, or `()` when there
    /// is none.
    type State: Clone + Send + Sync + 'static;

    /// Do the work.
    ///
    /// It runs at least once. If a worker dies during a job, the job runs
    /// again. Thus the work must be safe to repeat (idempotent).
    fn run(self, cx: JobContext<Self::State>) -> impl Future<Output = Result<(), JobError>> + Send;
}

/// How long a failed job waits before its next attempt: exponential, with
/// a ceiling, and jittered.
///
/// The wait before attempt `n + 1` is between half and all of
/// `base * 2^(n-1)`, and never above `max`. Jobs can fail together (such
/// as when a dependency went down). The jitter spreads them out, so they
/// do not all retry at the same moment. It is computed from the job's id
/// and attempt, so it is the same each time.
///
/// ```
/// use sokkel_jobs::Backoff;
/// use std::time::Duration;
///
/// let backoff = Backoff::exponential(Duration::from_secs(1), Duration::from_secs(60));
/// assert_eq!(backoff.ceiling(1), Duration::from_secs(1));
/// assert_eq!(backoff.ceiling(4), Duration::from_secs(8));
/// assert_eq!(backoff.ceiling(20), Duration::from_secs(60));
///
/// let id = uuid::Uuid::now_v7();
/// let delay = backoff.delay(id, 4);
/// assert!(delay >= Duration::from_secs(4) && delay <= Duration::from_secs(8));
/// assert_eq!(delay, backoff.delay(id, 4));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backoff {
    base: Duration,
    max: Duration,
}

impl Backoff {
    /// Two seconds, doubling, at most an hour. Twenty attempts take about
    /// ten hours.
    pub const DEFAULT: Backoff =
        Backoff::exponential(Duration::from_secs(2), Duration::from_secs(3600));

    /// Start at `base`, double with each attempt, never above `max`.
    pub const fn exponential(base: Duration, max: Duration) -> Backoff {
        Backoff { base, max }
    }

    /// About the same wait every time: between half of `delay` and all of
    /// it.
    ///
    /// ```
    /// use sokkel_jobs::Backoff;
    /// use std::time::Duration;
    ///
    /// let backoff = Backoff::fixed(Duration::from_secs(30));
    /// assert_eq!(backoff.ceiling(1), backoff.ceiling(9));
    /// ```
    pub const fn fixed(delay: Duration) -> Backoff {
        Backoff {
            base: delay,
            max: delay,
        }
    }

    /// The longest wait after the given attempt failed (attempts count
    /// from 1), before jitter.
    pub fn ceiling(&self, attempt: i32) -> Duration {
        let doublings = u32::try_from(attempt.saturating_sub(1))
            .unwrap_or(0)
            .min(31);
        self.base
            .saturating_mul(1u32 << doublings)
            .min(self.max.max(self.base))
    }

    /// The wait after the given attempt of the given job failed: between
    /// half the [`ceiling`](Backoff::ceiling) and all of it.
    pub fn delay(&self, id: Uuid, attempt: i32) -> Duration {
        let ceiling = self.ceiling(attempt);
        let half = ceiling / 2;
        half + ceiling
            .saturating_sub(half)
            .mul_f64(unit_fraction(id, attempt))
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Backoff::DEFAULT
    }
}

/// A number in `[0, 1)` that looks random, from a job's id and attempt.
fn unit_fraction(id: Uuid, attempt: i32) -> f64 {
    let (high, low) = id.as_u64_pair();
    // splitmix64: a good mix of every input bit.
    let mut z = high ^ low.rotate_left(17) ^ u64::from(attempt.unsigned_abs());
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    // The top 53 bits are exact in an f64.
    #[allow(clippy::cast_precision_loss)]
    let fraction = (z >> 11) as f64 / (1u64 << 53) as f64;
    fraction
}

/// Why a handler failed, and what the worker should do about it.
///
/// - [`JobError::retry`]: try again after the kind's [`Backoff`], while
///   attempts are left. Any error converts to this with `?`.
/// - [`JobError::retry_after`]: try again after the given wait, while
///   attempts are left (a rate limit's `Retry-After`).
/// - [`JobError::give_up`]: mark the job failed now, whatever attempts are
///   left. Use it when a retry would not help.
///
/// The message is kept on the job as its `last_error`.
///
/// ```
/// use sokkel_jobs::JobError;
/// use std::time::Duration;
///
/// fn parse(text: &str) -> Result<u32, JobError> {
///     Ok(text.parse::<u32>()?) // retried with backoff
/// }
/// assert_eq!(parse("x").unwrap_err().to_string(), "invalid digit found in string");
///
/// let later = JobError::retry_after(Duration::from_secs(30), "rate limited");
/// assert_eq!(later.delay(), Some(Duration::from_secs(30)));
/// assert!(!later.is_give_up());
/// assert!(JobError::give_up("no such account").is_give_up());
/// ```
pub struct JobError {
    message: String,
    action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Retry,
    RetryAfter(Duration),
    GiveUp,
}

impl JobError {
    /// Retry after the kind's backoff, while attempts are left.
    pub fn retry(message: impl fmt::Display) -> JobError {
        JobError {
            message: message.to_string(),
            action: Action::Retry,
        }
    }

    /// Retry after `delay`, while attempts are left.
    pub fn retry_after(delay: Duration, message: impl fmt::Display) -> JobError {
        JobError {
            message: message.to_string(),
            action: Action::RetryAfter(delay),
        }
    }

    /// Mark the job failed now, with no more attempts.
    pub fn give_up(message: impl fmt::Display) -> JobError {
        JobError {
            message: message.to_string(),
            action: Action::GiveUp,
        }
    }

    /// What went wrong.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether the job must fail without more attempts.
    pub fn is_give_up(&self) -> bool {
        self.action == Action::GiveUp
    }

    /// The wait that the handler asked for, if it named one.
    pub fn delay(&self) -> Option<Duration> {
        match self.action {
            Action::RetryAfter(delay) => Some(delay),
            Action::Retry | Action::GiveUp => None,
        }
    }
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl fmt::Debug for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobError")
            .field("message", &self.message)
            .field("action", &self.action)
            .finish()
    }
}

/// Any error retries, with its chain of sources in the message.
impl<E: std::error::Error> From<E> for JobError {
    fn from(error: E) -> Self {
        let mut message = error.to_string();
        let mut source = error.source();
        while let Some(cause) = source {
            message.push_str(": ");
            message.push_str(&cause.to_string());
            source = cause.source();
        }
        JobError::retry(message)
    }
}

/// What a handler gets in addition to its payload: the worker's state, the
/// pool, which attempt this is, and whether to stop.
///
/// It is cheap to clone.
///
/// ```
/// use serde::{Deserialize, Serialize};
/// use sokkel_jobs::{Job, JobContext, JobError};
/// use std::time::Duration;
///
/// #[derive(Serialize, Deserialize)]
/// struct Export { rows: u32 }
///
/// impl Job for Export {
///     const KIND: &'static str = "export";
///     type State = ();
///
///     async fn run(self, cx: JobContext<()>) -> Result<(), JobError> {
///         for _ in 0..self.rows {
///             // A long job checks between steps, and stops early when the
///             // worker shuts down: it will be run again, from the start.
///             if cx.is_stopping() {
///                 return Err(JobError::retry("stopped by shutdown"));
///             }
///             tokio::time::sleep(Duration::from_millis(1)).await;
///         }
///         tracing::info!(attempt = cx.attempt(), "exported");
///         Ok(())
///     }
/// }
/// ```
pub struct JobContext<S> {
    inner: Arc<ContextInner<S>>,
}

pub(crate) struct ContextInner<S> {
    pub(crate) pool: PgPool,
    pub(crate) state: S,
    pub(crate) id: Uuid,
    pub(crate) kind: String,
    pub(crate) queue: String,
    pub(crate) attempt: i32,
    pub(crate) max_attempts: i32,
    pub(crate) worker: Arc<str>,
    pub(crate) lease_id: Uuid,
    pub(crate) worker_stop: watch::Receiver<bool>,
    pub(crate) job_stop: watch::Receiver<bool>,
    pub(crate) completed: AtomicBool,
}

impl<S> Clone for JobContext<S> {
    fn clone(&self) -> Self {
        JobContext {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<S> JobContext<S> {
    pub(crate) fn new(inner: ContextInner<S>) -> Self {
        JobContext {
            inner: Arc::new(inner),
        }
    }

    pub(crate) fn completed(&self) -> bool {
        self.inner.completed.load(Ordering::SeqCst)
    }

    /// The worker's shared state.
    pub fn state(&self) -> &S {
        &self.inner.state
    }

    /// The worker's pool, for the handler's own queries and to enqueue
    /// more jobs.
    pub fn pool(&self) -> &PgPool {
        &self.inner.pool
    }

    /// The job's id.
    pub fn id(&self) -> Uuid {
        self.inner.id
    }

    /// The job's kind.
    pub fn kind(&self) -> &str {
        &self.inner.kind
    }

    /// The queue that the job came from.
    pub fn queue(&self) -> &str {
        &self.inner.queue
    }

    /// Which attempt this is. The first is 1.
    pub fn attempt(&self) -> i32 {
        self.inner.attempt
    }

    /// How many attempts the job gets.
    pub fn max_attempts(&self) -> i32 {
        self.inner.max_attempts
    }

    /// The name of the worker that runs the job.
    pub fn worker(&self) -> &str {
        &self.inner.worker
    }

    /// Whether the handler must stop. The worker is shutting down, or the
    /// job is no longer this worker's. In the second case, the job was
    /// cancelled, or its lease ran out and another worker can have claimed
    /// it.
    ///
    /// The handler decides how to stop. A worker that shuts down waits for
    /// its jobs up to its shutdown timeout. It then aborts them and puts
    /// them back in the queue.
    pub fn is_stopping(&self) -> bool {
        *self.inner.worker_stop.borrow() || *self.inner.job_stop.borrow()
    }

    /// Resolves when [`is_stopping`](JobContext::is_stopping) becomes
    /// true. Use it in `tokio::select!` beside the work.
    pub async fn stopping(&self) {
        tokio::select! {
            () = until_true(self.inner.worker_stop.clone()) => {}
            () = until_true(self.inner.job_stop.clone()) => {}
        }
    }

    /// Mark the job done inside the handler's own transaction. Then the
    /// handler's writes and the completion of the job commit together or
    /// not at all. If the transaction rolls back, the job is not done.
    ///
    /// It returns `false` when the job is no longer this worker's to
    /// finish (cancelled, or its lease ran out). The handler must then
    /// roll back.
    ///
    /// After a commit, the job is done, and what the handler returns
    /// changes nothing. After a rollback, the job is recorded as usual
    /// from what the handler returns.
    ///
    /// ```
    /// use serde::{Deserialize, Serialize};
    /// use sokkel_jobs::{Job, JobContext, JobError};
    ///
    /// #[derive(Serialize, Deserialize)]
    /// struct Credit { account: i64, cents: i64 }
    ///
    /// impl Job for Credit {
    ///     const KIND: &'static str = "credit";
    ///     type State = ();
    ///
    ///     async fn run(self, cx: JobContext<()>) -> Result<(), JobError> {
    ///         let mut tx = cx.pool().begin().await?;
    ///         sqlx::query("UPDATE balances SET cents = cents + $1 WHERE account = $2")
    ///             .bind(self.cents)
    ///             .bind(self.account)
    ///             .execute(&mut *tx)
    ///             .await?;
    ///         if !cx.complete(&mut tx).await? {
    ///             return Err(JobError::retry("no longer ours")); // dropped: rolled back
    ///         }
    ///         tx.commit().await?;
    ///         Ok(())
    ///     }
    /// }
    /// ```
    pub async fn complete(&self, conn: &mut PgConnection) -> Result<bool, Error> {
        let done = store::complete(&mut *conn, self.inner.id, self.inner.lease_id).await?;
        if done {
            self.inner.completed.store(true, Ordering::SeqCst);
        }
        Ok(done)
    }
}

/// Resolves when the value becomes true; never, if its sender is gone.
async fn until_true(mut rx: watch::Receiver<bool>) {
    if rx.wait_for(|stop| *stop).await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_its_ceiling() {
        let b = Backoff::exponential(Duration::from_secs(2), Duration::from_secs(100));
        let ceilings: Vec<u64> = (1..=8).map(|n| b.ceiling(n).as_secs()).collect();
        assert_eq!(ceilings, [2, 4, 8, 16, 32, 64, 100, 100]);
        assert_eq!(b.ceiling(0), Duration::from_secs(2));
        assert_eq!(b.ceiling(i32::MAX), Duration::from_secs(100));
    }

    #[test]
    fn jitter_stays_within_half_and_whole_and_spreads() {
        let b = Backoff::exponential(Duration::from_secs(60), Duration::from_secs(60));
        let delays: Vec<Duration> = (0..200).map(|_| b.delay(Uuid::now_v7(), 3)).collect();
        assert!(
            delays
                .iter()
                .all(|d| *d >= Duration::from_secs(30) && *d <= Duration::from_secs(60))
        );
        let low = delays
            .iter()
            .filter(|d| **d < Duration::from_secs(45))
            .count();
        assert!((40..160).contains(&low), "{low} of 200 in the lower half");
    }

    #[test]
    fn errors_convert_with_their_sources() {
        #[derive(Debug)]
        struct Outer(std::io::Error);
        impl fmt::Display for Outer {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("reading the file")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let e = JobError::from(Outer(std::io::Error::other("disk gone")));
        assert_eq!(e.message(), "reading the file: disk gone");
        assert!(!e.is_give_up());
        assert_eq!(e.delay(), None);
    }
}
