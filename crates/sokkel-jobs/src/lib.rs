//! A durable background job queue on Postgres, with no broker beside it.
//!
//! Jobs are rows in a table. A program enqueues a typed job, in its own
//! transaction if it likes, and workers in any number of processes claim
//! due jobs, run their handlers, retry failures with backoff, and enqueue
//! recurring jobs, all through the database the program already has.
//!
//! - [Quick start](#quick-start)
//! - [How it works](#how-it-works)
//! - [The tables](#the-tables)
//! - [Jobs](#jobs)
//! - [Enqueueing, and the outbox](#enqueueing-and-the-outbox)
//! - [Workers](#workers)
//! - [Failures and retries](#failures-and-retries)
//! - [Recurring jobs](#recurring-jobs)
//! - [Long jobs, leases and shutdown](#long-jobs-leases-and-shutdown)
//! - [Tracing and metrics](#tracing-and-metrics)
//! - [Administration](#administration)
//! - [Guarantees, and their limits](#guarantees-and-their-limits)
//! - [Testing](#testing)
//! - [Not included](#not-included)
//!
//! Runnable programs are in the crate's `examples/` directory: `worker`,
//! `enqueue`, `schedule` and `retries` (`cargo run --example worker`, with
//! `DATABASE_URL` pointing at a database they may create tables in).
//!
//! # Quick start
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
//! # sokkel_jobs::doc_support::with_database(|pool| async move {
//! use serde::{Deserialize, Serialize};
//! use sokkel_jobs::{Job, JobContext, JobError, State, Worker};
//!
//! /// Resize an uploaded image. The struct is the job's payload.
//! #[derive(Serialize, Deserialize)]
//! struct Resize {
//!     image: u64,
//!     width: u32,
//! }
//!
//! impl Job for Resize {
//!     const KIND: &'static str = "resize";
//!     type State = ();
//!
//!     async fn run(self, cx: JobContext<()>) -> Result<(), JobError> {
//!         println!("resizing {} to {} px, attempt {}", self.image, self.width, cx.attempt());
//!         Ok(())
//!     }
//! }
//!
//! // Once, at start-up: the job tables.
//! sokkel_jobs::MIGRATOR.run(&pool).await?;
//!
//! // Anywhere: enqueue.
//! let id = sokkel_jobs::enqueue(&pool, Resize { image: 7, width: 320 }).await?.id();
//!
//! // In the worker process: `Worker::new(...).register::<Resize>().run(shutdown_signal())`.
//! // Here, run what is due and return.
//! Worker::new(pool.clone(), ()).register::<Resize>().drain().await?;
//!
//! let job = sokkel_jobs::admin::get(&pool, id).await?.expect("it exists");
//! assert_eq!(job.state, State::Done);
//! # Ok(()) }).await }
//! ```
//!
//! # How it works
//!
//! - **A job is a row** in `sokkel_jobs`: its id (a UUID v7), queue, kind,
//!   JSON payload, priority, `run_at`, attempts and maximum, state
//!   ([`State`]: queued, running, done, failed, cancelled), last error,
//!   timestamps, an optional unique key, and a lease (`locked_by`,
//!   `locked_until`).
//! - **Claiming** is one short statement: `UPDATE ... WHERE id IN (SELECT
//!   ... FOR UPDATE SKIP LOCKED)`. Rows another worker is claiming are
//!   skipped rather than waited for, so workers never block each other
//!   and never claim the same job. The claim sets the job running, counts
//!   the attempt and gives the worker a lease.
//! - **The handler runs outside any transaction** the worker holds: a
//!   long job holds no lock and no connection. While it runs, the worker
//!   renews its lease; when it returns, one more short statement records
//!   done, a retry, or failure, if the lease is still this worker's.
//! - **A dead worker's jobs come back.** Workers take back jobs whose
//!   lease ran out, and queue them again (the attempt that died counts).
//! - **Waking is by `LISTEN/NOTIFY`.** A trigger notifies on every newly
//!   queued job, when its transaction commits; idle workers wake at once.
//!   A worker with nothing due sleeps until the next job scheduled for
//!   later is due, and polls every few seconds in case a notification was
//!   lost. There is no busy polling.
//!
//! # The tables
//!
//! [`MIGRATOR`] is a sqlx [`Migrator`](sqlx::migrate::Migrator) with the
//! tables, the trigger and the indexes. It records what it ran in its own
//! table, `_sokkel_jobs_migrations` ([`MIGRATIONS_TABLE`]), so its
//! versions never collide with the application's own migrations and both
//! can be run, in either order, at start-up:
//!
//! ```no_run
//! # async fn start(pool: sqlx::PgPool) -> Result<(), sqlx::migrate::MigrateError> {
//! // sqlx::migrate!().run(&pool).await?;  // the application's own
//! sokkel_jobs::MIGRATOR.run(&pool).await?;
//! # Ok(()) }
//! ```
//!
//! A later version of this crate that changes the tables adds a migration,
//! which the same call applies. The SQL is in the crate's `migrations/`
//! directory for reading; a program that wants one migration history can
//! copy it into its own instead, and take on applying later changes by
//! hand.
//!
//! # Jobs
//!
//! A kind of job is a type implementing [`Job`]: serde for the payload, a
//! [`KIND`](Job::KIND) that names it in the table, and an async
//! [`run`](Job::run). Constants set the kind's defaults: its queue,
//! maximum attempts, priority and [`Backoff`]. The handler gets the
//! payload by value and a [`JobContext`]: the worker's shared state (one
//! type per worker, `()` if none), the pool, and the attempt.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//! use sokkel_jobs::{Job, JobContext, JobError};
//!
//! #[derive(Clone)]
//! struct App {
//!     http: String, // a client, in a real program
//! }
//!
//! #[derive(Serialize, Deserialize)]
//! struct Webhook {
//!     url: String,
//!     body: serde_json::Value,
//! }
//!
//! impl Job for Webhook {
//!     const KIND: &'static str = "webhook";
//!     const QUEUE: &'static str = "outbound";
//!     const MAX_ATTEMPTS: i32 = 8;
//!     type State = App;
//!
//!     async fn run(self, cx: JobContext<App>) -> Result<(), JobError> {
//!         let _client = &cx.state().http;
//!         // post self.body to self.url; `?` on its error retries
//!         Ok(())
//!     }
//! }
//! ```
//!
//! # Enqueueing, and the outbox
//!
//! [`enqueue`] and [`Enqueue::execute`] take anything sqlx can get a
//! connection from: the pool, a connection, or the caller's open
//! transaction. Given a transaction, the job is part of it: it exists
//! exactly when the business change that called for it commits, and not
//! at all if it rolls back. This is the **transactional outbox** pattern
//! with the job table as the outbox: no message can be sent for a change
//! that was undone, and none lost for a change that was made, without a
//! two-phase commit or a relay. Workers are notified at the commit.
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
//! # sokkel_jobs::doc_support::with_database(|pool| async move {
//! # use serde::{Deserialize, Serialize};
//! # use sokkel_jobs::{Job, JobContext, JobError};
//! # #[derive(Serialize, Deserialize)]
//! # struct SendReceipt { order: i64 }
//! # impl Job for SendReceipt {
//! #     const KIND: &'static str = "send_receipt";
//! #     type State = ();
//! #     async fn run(self, _cx: JobContext<()>) -> Result<(), JobError> { Ok(()) }
//! # }
//! use sokkel_jobs::Enqueue;
//! use std::time::Duration;
//!
//! # sqlx::query("CREATE TABLE orders (id bigint PRIMARY KEY, paid boolean)").execute(&pool).await?;
//! # sqlx::query("INSERT INTO orders VALUES (42, false)").execute(&pool).await?;
//! let mut tx = pool.begin().await?;
//! sqlx::query("UPDATE orders SET paid = true WHERE id = $1").bind(42_i64).execute(&mut *tx).await?;
//! // The receipt goes out if and only if the payment commits.
//! sokkel_jobs::enqueue(&mut *tx, SendReceipt { order: 42 }).await?;
//! // A follow-up tomorrow, at most one per order however often this runs.
//! Enqueue::new(SendReceipt { order: 42 })
//!     .delay(Duration::from_secs(24 * 3600))
//!     .unique_key("follow-up:42")
//!     .execute(&mut *tx)
//!     .await?;
//! tx.commit().await?;
//! # Ok(()) }).await }
//! ```
//!
//! In a future that must be `Send`, such as a web handler's or a spawned
//! task's, use [`enqueue_on`] and [`Enqueue::execute_on`]: they take the
//! connection itself (`&mut *tx`), where the generic forms leave the
//! compiler unable to prove their futures `Send` on a borrowed connection.
//!
//! A unique key makes enqueueing a no-op while a queued or running job of
//! the same kind holds it ([`Enqueued::Duplicate`] gives that job's id);
//! once it finishes, the key is free. `run_at` and `delay` hold a job
//! until a time, compared with the database's clock.
//!
//! # Workers
//!
//! A [`Worker`] serves queues: the queues of the kinds it registers, with
//! [`Worker::DEFAULT_CONCURRENCY`] jobs at once each, or as
//! [`Worker::queue`] says. It claims only kinds it registered, so workers
//! with different kinds can share a queue. [`Worker::run`] runs until a
//! signal and then shuts down gracefully; [`Worker::start`] returns a
//! [`RunningWorker`] to shut down later. The example of [`Worker::run`]
//! has a `shutdown_signal` for Ctrl-C and SIGTERM.
//!
//! ```no_run
//! # use serde::{Deserialize, Serialize};
//! # use sokkel_jobs::{Job, JobContext, JobError};
//! # #[derive(Clone)] struct App;
//! # #[derive(Serialize, Deserialize)] struct Webhook;
//! # impl Job for Webhook {
//! #     const KIND: &'static str = "webhook";
//! #     const QUEUE: &'static str = "outbound";
//! #     type State = App;
//! #     async fn run(self, _cx: JobContext<App>) -> Result<(), JobError> { Ok(()) }
//! # }
//! # #[derive(Serialize, Deserialize)] struct Resize;
//! # impl Job for Resize {
//! #     const KIND: &'static str = "resize";
//! #     type State = App;
//! #     async fn run(self, _cx: JobContext<App>) -> Result<(), JobError> { Ok(()) }
//! # }
//! use sokkel_jobs::Worker;
//! use std::time::Duration;
//!
//! # async fn shutdown_signal() {}
//! # async fn serve(pool: sqlx::PgPool, app: App) -> Result<(), sokkel_jobs::Error> {
//! Worker::new(pool, app)
//!     .register::<Webhook>()
//!     .register::<Resize>()
//!     .queue("outbound", 16)
//!     .queue("default", 2)
//!     .shutdown_timeout(Duration::from_secs(20))
//!     .run(shutdown_signal())
//!     .await
//! # }
//! ```
//!
//! A worker runs inside the program's Tokio runtime: in the web server's
//! process as a background task, or in a process of its own. Once
//! started, database errors are logged and retried; they never stop it.
//!
//! # Failures and retries
//!
//! A handler that returns an error is retried after its kind's
//! [`Backoff`] (exponential with jitter, two seconds doubling to an hour by
//! default), up to [`MAX_ATTEMPTS`](Job::MAX_ATTEMPTS) (20 by default);
//! then the job is failed and kept, with its last error, for inspection
//! and [`admin::retry`]. A [`JobError`] chooses: `?` or
//! [`JobError::retry`] to back off, [`JobError::retry_after`] to wait as
//! long as the handler says, [`JobError::give_up`] to fail now. A panic is
//! caught and counts as a failed attempt; a payload that no longer decodes
//! fails at once.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//! use sokkel_jobs::{Backoff, Job, JobContext, JobError};
//! use std::time::Duration;
//!
//! #[derive(Serialize, Deserialize)]
//! struct Charge { invoice: u64 }
//!
//! impl Job for Charge {
//!     const KIND: &'static str = "charge";
//!     const MAX_ATTEMPTS: i32 = 5;
//!     const BACKOFF: Backoff = Backoff::exponential(Duration::from_secs(30), Duration::from_secs(1800));
//!     type State = ();
//!
//!     async fn run(self, _cx: JobContext<()>) -> Result<(), JobError> {
//!         match call_the_bank(self.invoice) {
//!             Ok(()) => Ok(()),
//!             Err(Bank::Busy { retry_in }) => Err(JobError::retry_after(retry_in, "bank busy")),
//!             Err(Bank::CardDeclined) => Err(JobError::give_up("card declined")),
//!         }
//!     }
//! }
//! # enum Bank { Busy { retry_in: Duration }, CardDeclined }
//! # fn call_the_bank(_: u64) -> Result<(), Bank> { Ok(()) }
//! ```
//!
//! # Recurring jobs
//!
//! [`Worker::schedule`] declares a job to enqueue on a [`Schedule`]: every
//! interval (aligned to the epoch, so hourly is on the hour) or a cron
//! expression, in UTC. Schedules are rows too (`sokkel_jobs_schedules`),
//! each with its next run. Every worker enqueues the due runs of every
//! schedule, in one transaction that locks the schedule's row with `SKIP
//! LOCKED`, inserts the run's job with the unique key `name@time`, and
//! moves the schedule to its next run; so however many workers run, each
//! run is enqueued once. Runs missed while no worker was up collapse into
//! one.
//!
//! ```no_run
//! # use serde::{Deserialize, Serialize};
//! # use sokkel_jobs::{Job, JobContext, JobError};
//! # #[derive(Serialize, Deserialize)] struct Purge;
//! # impl Job for Purge {
//! #     const KIND: &'static str = "purge";
//! #     type State = ();
//! #     async fn run(self, _cx: JobContext<()>) -> Result<(), JobError> { Ok(()) }
//! # }
//! # #[derive(Serialize, Deserialize)] struct Heartbeat;
//! # impl Job for Heartbeat {
//! #     const KIND: &'static str = "heartbeat";
//! #     type State = ();
//! #     async fn run(self, _cx: JobContext<()>) -> Result<(), JobError> { Ok(()) }
//! # }
//! use sokkel_jobs::{Schedule, Worker};
//! use std::time::Duration;
//!
//! # async fn serve(pool: sqlx::PgPool) -> Result<(), sokkel_jobs::Error> {
//! let worker = Worker::new(pool, ())
//!     .register::<Purge>()
//!     .register::<Heartbeat>()
//!     .schedule("nightly-purge", Schedule::cron("15 3 * * *")?, Purge)
//!     .schedule("heartbeat", Schedule::every(Duration::from_secs(60)), Heartbeat)
//!     .start()
//!     .await?;
//! # worker.shutdown().await }
//! ```
//!
//! # Long jobs, leases and shutdown
//!
//! A claimed job is leased to its worker for [`Worker::lease`] (30
//! seconds by default), renewed every third of that while the handler
//! runs, so a job may run for hours. If the worker dies, the lease runs
//! out and another worker takes the job back. If the job stops being the
//! worker's while it runs (cancelled, or its lease was lost to a long
//! pause), the handler sees [`JobContext::is_stopping`] and what it
//! returns is not recorded.
//!
//! [`RunningWorker::shutdown`] stops claiming, tells handlers to stop
//! (the same `is_stopping`, and [`JobContext::stopping`] to await), waits
//! up to [`Worker::shutdown_timeout`] for them, then aborts the rest and
//! puts them back in their queues with the attempt not counted.
//!
//! # Tracing and metrics
//!
//! Each job runs in a `tracing` span named `job` with its `id`, `kind`,
//! `queue` and `attempt`; the worker logs its start (debug), success
//! (info), retries (warn) and failures (error) inside it. For counters and
//! timings, [`Worker::on_event`] is called with every [`Event`]: feed them
//! to the metrics library the program uses. [`admin::counts`] gives the
//! depth of each queue by state, for a gauge.
//!
//! # Administration
//!
//! The [`admin`] module lists jobs by state, queue and kind, gets one,
//! retries a failed or cancelled one, cancels, purges finished jobs older
//! than an age, counts, and lists or removes schedules. Each takes an
//! executor, so an operator's action can share a transaction with its
//! audit record.
//!
//! # Guarantees, and their limits
//!
//! - **At least once.** A job runs until one attempt is recorded as done,
//!   failed for good, or cancelled. A worker that dies after the work but
//!   before recording it, or whose lease runs out in a long pause, leaves
//!   the job to run again. Handlers must be idempotent; where the work is
//!   in the same database, [`JobContext::complete`] marks the job done in
//!   the handler's own transaction, so the work and its completion commit
//!   together: exactly once for that work.
//! - **One claim at a time.** A job is claimed by one worker; it can be
//!   claimed again only after that lease ran out or the job was cancelled.
//!   The earlier attempt's handler is told to stop, not killed, so for a
//!   while two attempts can run at once; each claim has its own token, and
//!   only the current one can record an outcome. Leases follow the
//!   database's clock, so the workers' clocks do not matter.
//! - **Exactly when the transaction commits**, for jobs enqueued in it.
//! - **De-duplication by unique key** covers queued and running jobs of
//!   the same kind, not finished ones.
//! - **Order:** among due jobs of a queue, higher priority first, then
//!   earlier `run_at`. With more than one job running at once, they may
//!   finish in any order; nothing orders jobs across queues.
//! - **Timing:** a job runs at its `run_at` or later, typically within
//!   milliseconds when a worker is free; how much later depends on free
//!   workers, not on polling.
//! - **Cost:** each job takes a few short statements (insert, claim with
//!   others in a batch, finish, and a lease renewal per third of the
//!   lease while it runs), so throughput is bounded by what Postgres
//!   writes, not by a broker. Finished jobs stay in the table until
//!   purged; purge them on a schedule.
//!
//! # Testing
//!
//! [`Worker::drain`] runs every due job and returns, so a test can
//! enqueue (or call code that enqueues), drain, and check the outcome,
//! with no background tasks and no sleeping. With `#[sqlx::test]`, pass
//! [`MIGRATOR`] as the migrator, or run it first in a test that uses the
//! application's:
//!
//! ```no_run
//! # mod app { pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate::Migrator::DEFAULT; }
//! #[sqlx::test(migrator = "app::MIGRATOR")]
//! async fn paying_sends_a_receipt(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
//!     sokkel_jobs::MIGRATOR.run(&pool).await?;
//!     // pay(&pool, ...).await?;
//!     // let ran = Worker::new(pool.clone(), state).register::<SendReceipt>().drain().await?;
//!     Ok(())
//! }
//! ```
//!
//! A job waiting for later, or for a retry, can be made due by setting
//! its `run_at` to `now()` in SQL.
//!
//! # Not included
//!
//! Possible later work: jobs that wait for other jobs (workflows), rate
//! limits per queue across workers, pausing a queue, unique keys that also
//! cover finished jobs, time zones for cron, and keeping a history of
//! every attempt (only the last error is kept).

#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::doc_markdown
)]

pub mod admin;
#[doc(hidden)]
pub mod doc_support;
mod enqueue;
mod error;
mod job;
mod migrate;
mod record;
mod schedule;
mod store;
mod worker;

pub use enqueue::{Enqueue, Enqueued, enqueue, enqueue_on};
pub use error::Error;
pub use job::{Backoff, DEFAULT_QUEUE, Job, JobContext, JobError};
pub use migrate::{MIGRATIONS_TABLE, MIGRATOR};
pub use record::{JobRecord, State, UnknownState};
pub use schedule::Schedule;
pub use worker::{Event, JobInfo, RunningWorker, Worker};
