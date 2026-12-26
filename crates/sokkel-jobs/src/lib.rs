//! A durable background job queue on Postgres. It needs no broker.
//!
//! Jobs are rows in a table. A program enqueues a typed job, and can do so
//! in its own transaction. Workers in any number of processes claim due
//! jobs and run their handlers. They retry failures with backoff, and
//! enqueue recurring jobs. All this goes through the database that the
//! program already has.
//!
//! Contents:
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
//! `enqueue`, `schedule` and `retries`. Run one with
//! `cargo run --example worker`. `DATABASE_URL` must point at a database
//! that they may create tables in.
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
//! - **A job is a row** in `sokkel_jobs`. The row has:
//!   - its id (a UUID v7), queue, kind, JSON payload and priority
//!   - `run_at`, attempts and maximum
//!   - its state ([`State`]: queued, running, done, failed, cancelled)
//!   - its last error and timestamps
//!   - an optional unique key
//!   - a lease (`locked_by`, `locked_until`)
//! - **A claim** is one short statement:
//!   `UPDATE ... WHERE id IN (SELECT ... FOR UPDATE SKIP LOCKED)`. A
//!   worker skips rows that another worker claims, and does not wait for
//!   them. Thus workers never block each other and never claim the same
//!   job. The claim sets the job running, counts the attempt and gives the
//!   worker a lease.
//! - **The handler runs outside any transaction** that the worker holds.
//!   Thus a long job holds no lock and no connection. While it runs, the
//!   worker renews its lease. When it returns, one more short statement
//!   records done, a retry, or failure, if the lease is still this
//!   worker's.
//! - **The jobs of a dead worker come back.** Workers take back jobs whose
//!   lease ran out, and queue them again. The attempt that died counts.
//! - **`LISTEN/NOTIFY` wakes workers.** A trigger notifies on every newly
//!   queued job, when its transaction commits, and idle workers wake at
//!   once. If nothing is due, a worker sleeps until the next scheduled job
//!   is due. It also polls every few seconds in case a notification was
//!   lost. There is no busy polling.
//!
//! # The tables
//!
//! [`MIGRATOR`] is a sqlx [`Migrator`](sqlx::migrate::Migrator) with the
//! tables, the trigger and the indexes. It records what it ran in its own
//! table, `_sokkel_jobs_migrations` ([`MIGRATIONS_TABLE`]). Thus its
//! versions never collide with the application's own migrations. You can
//! run both at start-up, in either order:
//!
//! ```no_run
//! # async fn start(pool: sqlx::PgPool) -> Result<(), sqlx::migrate::MigrateError> {
//! // sqlx::migrate!().run(&pool).await?;  // the application's own
//! sokkel_jobs::MIGRATOR.run(&pool).await?;
//! # Ok(()) }
//! ```
//!
//! If a later version of this crate changes the tables, it adds a
//! migration, which the same call applies. The SQL is in the crate's
//! `migrations/` directory, to read. If a program must have one migration
//! history, it can copy the SQL into its own. You must then apply later
//! changes by hand.
//!
//! # Jobs
//!
//! A kind of job is a type that implements [`Job`]. It has serde for the
//! payload, a [`KIND`](Job::KIND) that names it in the table, and an async
//! [`run`](Job::run). Constants set the defaults of the kind: its queue,
//! maximum attempts, priority and [`Backoff`].
//!
//! The handler gets the payload by value and a [`JobContext`]. The context
//! has the shared state of the worker (one type per worker, `()` if none),
//! the pool, and the attempt.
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
//! [`enqueue`] and [`Enqueue::execute`] take anything that sqlx can get a
//! connection from: the pool, a connection, or the caller's open
//! transaction. If you give a transaction, the job is part of it. The job
//! exists exactly when the business change that needs it commits, and not
//! at all if it rolls back.
//!
//! This is the **transactional outbox** pattern, with the job table as the
//! outbox. No message can be sent for a change that was undone, and none
//! is lost for a change that was made. It needs no two-phase commit and no
//! relay. Workers are notified at the commit.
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
//! Some futures must be `Send`, such as that of a web handler or a spawned
//! task. In these, use [`enqueue_on`] and [`Enqueue::execute_on`], which
//! take the connection itself (`&mut *tx`). With the generic forms, the
//! compiler cannot prove that the futures are `Send` on a borrowed
//! connection.
//!
//! While a queued or running job of the same kind holds a unique key, an
//! enqueue with that key adds nothing. [`Enqueued::Duplicate`] gives the
//! id of that job. After the job finishes, the key is free. `run_at` and
//! `delay` hold a job until a time, compared with the database's clock.
//!
//! # Workers
//!
//! A [`Worker`] serves queues. These are the queues of the kinds that it
//! registers, each with [`Worker::DEFAULT_CONCURRENCY`] jobs at the same
//! time, or as [`Worker::queue`] says. It claims only kinds that it
//! registered. Thus workers with different kinds can share a queue.
//!
//! [`Worker::run`] runs until a signal and then shuts down gracefully.
//! [`Worker::start`] returns a [`RunningWorker`] to shut down later. The
//! example of [`Worker::run`] has a `shutdown_signal` for Ctrl-C and
//! SIGTERM.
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
//! A worker runs inside the program's Tokio runtime. It can be a
//! background task in the web server's process, or a process of its own.
//! After it starts, database errors are logged and retried. They never
//! stop it.
//!
//! # Failures and retries
//!
//! If a handler returns an error, the job is retried after the [`Backoff`]
//! of its kind. The default is exponential with jitter, from two seconds
//! and doubling to an hour. A job has at most
//! [`MAX_ATTEMPTS`](Job::MAX_ATTEMPTS) attempts (20 by default). After
//! that it is failed. It is kept with its last error, for inspection and
//! [`admin::retry`].
//!
//! A [`JobError`] says what to do:
//!
//! - `?` or [`JobError::retry`] waits for the backoff.
//! - [`JobError::retry_after`] waits as long as the handler says.
//! - [`JobError::give_up`] fails the job now.
//!
//! A panic is caught and counts as a failed attempt. A payload that no
//! longer decodes fails at once.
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
//! [`Worker::schedule`] declares a job to enqueue on a [`Schedule`], in
//! UTC. A schedule is an interval or a cron expression. Intervals are
//! aligned to the epoch, so an hourly job runs on the hour. Schedules are
//! also rows (`sokkel_jobs_schedules`), each with its next run.
//!
//! Every worker enqueues the due runs of every schedule. In one
//! transaction, it:
//!
//! 1. locks the schedule's row with `SKIP LOCKED`
//! 2. inserts the run's job with the unique key `name@time`
//! 3. moves the schedule to its next run
//!
//! Thus each run is enqueued once, however many workers run. Runs missed
//! while no worker was up become one run.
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
//! A claimed job is leased to its worker for [`Worker::lease`] (30 seconds
//! by default). The worker renews the lease every third of that while the
//! handler runs, so a job can run for hours. If the worker dies, the lease
//! runs out and another worker takes the job back.
//!
//! A job can stop being the worker's while it runs. It was cancelled, or
//! its lease was lost in a long pause. The handler then sees
//! [`JobContext::is_stopping`], and what it returns is not recorded.
//!
//! [`RunningWorker::shutdown`] does these steps:
//!
//! 1. It stops the claims.
//! 2. It tells handlers to stop: the same `is_stopping`, and
//!    [`JobContext::stopping`] to await.
//! 3. It waits for them up to [`Worker::shutdown_timeout`].
//! 4. It aborts the rest and puts them back in their queues. That attempt
//!    does not count.
//!
//! # Tracing and metrics
//!
//! Each job runs in a `tracing` span named `job` with its `id`, `kind`,
//! `queue` and `attempt`. Inside it, the worker logs the start (debug),
//! success (info), retries (warn) and failures (error).
//!
//! For counters and timings, set a hook with [`Worker::on_event`]. The
//! worker calls it with every [`Event`]. Send the events to the metrics
//! library that the program uses. [`admin::counts`] gives the depth of
//! each queue by state, for a gauge.
//!
//! # Administration
//!
//! The [`admin`] module can:
//!
//! - list jobs by state, queue and kind, and get one job
//! - retry a failed or cancelled job
//! - cancel a job
//! - purge finished jobs older than an age
//! - count jobs
//! - list or remove schedules
//!
//! Each function takes an executor. Thus the action of an operator can
//! share a transaction with its audit record.
//!
//! # Guarantees, and their limits
//!
//! - **At least once.** A job runs until one attempt is recorded as done,
//!   failed for good, or cancelled. A worker can die after the work but
//!   before the record, or its lease can run out in a long pause. The job
//!   then runs again. Thus handlers must be idempotent.
//! - **Exactly once for work in the same database.**
//!   [`JobContext::complete`] marks the job done in the handler's own
//!   transaction. Thus the work and its completion commit together.
//! - **One claim at a time.** One worker claims a job. It can be claimed
//!   again only after that lease ran out or the job was cancelled. The
//!   handler of the earlier attempt is told to stop, but is not killed.
//!   Thus two attempts can run at the same time for a while. Each claim
//!   has its own token, and only the current one can record an outcome.
//!   Leases use the database's clock, so the workers' clocks do not
//!   matter.
//! - **Exactly when the transaction commits**, for jobs enqueued in it.
//! - **De-duplication by unique key** applies to queued and running jobs
//!   of the same kind, not to finished ones.
//! - **Order:** among due jobs of a queue, higher priority runs first,
//!   then earlier `run_at`. If more than one job runs at the same time,
//!   they can finish in any order. There is no order between queues.
//! - **Timing:** a job runs at its `run_at` or later, usually within
//!   milliseconds when a worker is free. How much later depends on free
//!   workers, not on polling.
//! - **Cost:** each job takes a few short statements: an insert, a claim
//!   with others in a batch, and a finish. While it runs, there is also a
//!   lease renewal per third of the lease. Thus what Postgres writes
//!   limits the throughput, not a broker. Finished jobs stay in the table,
//!   so purge them on a schedule.
//!
//! # Testing
//!
//! [`Worker::drain`] runs every due job and returns. Thus a test can
//! enqueue (or call code that enqueues), drain, and check the outcome. It
//! needs no background tasks and no sleep.
//!
//! With `#[sqlx::test]`, pass [`MIGRATOR`] as the migrator. If a test uses
//! the application's migrator, run it first in the test:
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
//! A job can wait for a later time, or for a retry. To make it due, set
//! its `run_at` to `now()` in SQL.
//!
//! # Not included
//!
//! These are possible later work:
//!
//! - jobs that wait for other jobs (workflows)
//! - rate limits per queue across workers
//! - a pause of a queue
//! - unique keys that also apply to finished jobs
//! - time zones for cron
//! - a history of every attempt (only the last error is kept)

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
