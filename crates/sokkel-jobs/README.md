# sokkel-jobs

A durable background job queue on Postgres, with no broker beside it.
Jobs are rows; a program enqueues typed jobs, in its own transaction if it
likes, and workers in any number of processes claim them with
`FOR UPDATE SKIP LOCKED`, run their handlers, retry failures with
backoff, and enqueue recurring jobs.

- [Quick start](#quick-start)
- [How it works](#how-it-works)
- [The tables](#the-tables)
- [Enqueueing, and the outbox](#enqueueing-and-the-outbox)
- [Workers](#workers)
- [Failures and retries](#failures-and-retries)
- [Recurring jobs](#recurring-jobs)
- [Leases and shutdown](#leases-and-shutdown)
- [Tracing and metrics](#tracing-and-metrics)
- [Administration](#administration)
- [Guarantees, and their limits](#guarantees-and-their-limits)
- [Testing](#testing)
- [Examples](#examples)
- [Dependencies](#dependencies)
- [Not included](#not-included)

The API documentation (`cargo doc -p sokkel-jobs --open`) is the full
guide, with a tested example for every part.

## Quick start

```rust
use serde::{Deserialize, Serialize};
use sokkel_jobs::{Job, JobContext, JobError, Worker};

/// Resize an uploaded image. The struct is the job's payload.
#[derive(Serialize, Deserialize)]
struct Resize {
    image: u64,
    width: u32,
}

impl Job for Resize {
    const KIND: &'static str = "resize";
    type State = (); // the worker's shared state, given to every handler

    async fn run(self, cx: JobContext<()>) -> Result<(), JobError> {
        println!("resizing {} to {} px, attempt {}", self.image, self.width, cx.attempt());
        Ok(())
    }
}

async fn main_like(pool: sqlx::PgPool) -> Result<(), sokkel_jobs::Error> {
    // At start-up, beside the application's own migrations.
    sokkel_jobs::MIGRATOR.run(&pool).await?;

    // Anywhere, in a transaction or not.
    sokkel_jobs::enqueue(&pool, Resize { image: 7, width: 320 }).await?;

    // In the worker process (or as a task in the web server's).
    Worker::new(pool, ())
        .register::<Resize>()
        .run(async { let _ = tokio::signal::ctrl_c().await; })
        .await
}
```

## How it works

- **A job is a row** in `sokkel_jobs`: id (UUID v7), queue, kind, JSON
  payload, priority, `run_at`, attempts and maximum, state (`queued`,
  `running`, `done`, `failed`, `cancelled`), last error, timestamps, an
  optional unique key, and a lease (`locked_by`, `locked_until`).
- **Claiming** is one short `UPDATE ... WHERE id IN (SELECT ... FOR UPDATE
  SKIP LOCKED)`: workers skip rows another is claiming instead of waiting,
  so they never block each other or claim the same job.
- **Handlers run outside any transaction** the worker holds, so a long job
  holds no lock. The worker renews the job's lease while it runs, and
  records the outcome in one more short statement.
- **A dead worker's jobs come back** when their lease runs out.
- **`LISTEN/NOTIFY` wakes idle workers** when a job is queued (at commit).
  A worker with nothing due sleeps until the next job for later is due, and
  polls every few seconds in case a notification was lost.

## The tables

`sokkel_jobs::MIGRATOR` is a sqlx `Migrator` with the job tables, the
trigger and the indexes. It records what it ran in its own table,
`_sokkel_jobs_migrations`, so its versions never collide with the
application's migrations; run both at start-up. A later version that
changes the tables adds a migration the same call applies. The SQL is in
[`migrations/`](migrations); a program that wants one history can copy it
into its own and apply later changes by hand.

## Enqueueing, and the outbox

`enqueue` and `Enqueue::execute` take the pool, a connection, or the
caller's open transaction. Given a transaction, the job exists exactly when
the business change commits, and not at all if it rolls back: the
**transactional outbox** pattern, with the job table as the outbox.

```rust
let mut tx = pool.begin().await?;
sqlx::query("UPDATE orders SET paid = true WHERE id = $1").bind(42_i64).execute(&mut *tx).await?;
sokkel_jobs::enqueue(&mut *tx, SendReceipt { order: 42 }).await?;
Enqueue::new(SendReceipt { order: 42 })
    .delay(Duration::from_secs(24 * 3600))   // or .run_at(time)
    .unique_key("follow-up:42")              // no-op while one is queued or running
    .priority(5)
    .execute(&mut *tx)
    .await?;
tx.commit().await?;
```

`enqueue` and `execute` are generic over sqlx's `Acquire`, and the compiler
cannot prove their futures `Send` on a borrowed connection. Where the
future must be `Send` (a web handler, a spawned task), use `enqueue_on`
and `Enqueue::execute_on`, which take the connection itself
(`&mut *tx`):

```rust
let mut tx = pool.begin().await?;
sokkel_jobs::enqueue_on(&mut tx, SendReceipt { order: 42 }).await?;
tx.commit().await?;
```

| Option | Default | Meaning |
|---|---|---|
| `queue` | `Job::QUEUE` (`"default"`) | The queue it waits in |
| `priority` | `Job::PRIORITY` (0) | Higher runs first among due jobs |
| `max_attempts` | `Job::MAX_ATTEMPTS` (20) | Attempts before it fails |
| `run_at`, `delay` | now | Not before then, by the database's clock |
| `unique_key` | none | Nothing enqueued while a queued or running job of the kind holds the key |

## Workers

```rust
Worker::new(pool, app_state)
    .register::<Webhook>()          // serves Webhook::QUEUE
    .register::<Resize>()
    .queue("outbound", 16)          // at most 16 of its jobs at once
    .queue("default", 2)
    .schedule("nightly-purge", Schedule::cron("15 3 * * *")?, Purge)
    .lease(Duration::from_secs(30))
    .poll_interval(Duration::from_secs(5))
    .shutdown_timeout(Duration::from_secs(20))
    .on_event(|event| metrics(event))
    .run(shutdown_signal())         // or .start() for a RunningWorker
    .await?;
```

A worker claims only the kinds it registered, so workers with different
kinds can share a queue. Once started, database errors are logged and
retried, never fatal.

## Failures and retries

A handler returns `Ok(())`, or a `JobError`:

| Error | Then |
|---|---|
| `?` on any error, or `JobError::retry(msg)` | Retry after the kind's `Backoff` |
| `JobError::retry_after(wait, msg)` | Retry after `wait` |
| `JobError::give_up(msg)` | Fail now |
| a panic | A failed attempt, retried |
| a payload that no longer decodes | Fail now |

The default backoff starts at two seconds and doubles to an hour, drawn
between half and all of that (jitter, so jobs that failed together do not
retry together). After `MAX_ATTEMPTS` the job is `failed` and kept, with
its last error, until `admin::retry` queues it again or `admin::purge`
deletes it.

## Recurring jobs

`Worker::schedule(name, schedule, job)` enqueues `job` on a `Schedule`:
`Schedule::every(interval)` (aligned to the epoch, so hourly is on the
hour) or `Schedule::cron("m h dom mon dow")` (UTC; `*`, numbers, ranges,
steps, lists, `@daily` and friends). Schedules are rows with their next
run. Every worker enqueues due runs in a transaction that locks the
schedule's row with `SKIP LOCKED`, inserts the run's job with the unique
key `name@time`, and moves the schedule on: each run is enqueued once
however many workers run, and runs missed while none was up collapse into
one. `admin::unschedule` removes a schedule.

## Leases and shutdown

A claimed job is leased for 30 seconds by default, renewed every third of
that while the handler runs. If the worker dies the lease runs out and
another worker takes the job back, counting the attempt. If a job stops
being the worker's while it runs (cancelled, or its lease lost),
`JobContext::is_stopping()` turns true and its outcome is not recorded.

`RunningWorker::shutdown` stops claiming, tells handlers to stop (the same
`is_stopping()`, or `stopping().await`), waits up to the shutdown timeout,
then aborts what still runs and puts it back in its queue with the attempt
not counted.

## Tracing and metrics

Each job runs in a `tracing` span `job` with `id`, `kind`, `queue` and
`attempt`. `Worker::on_event` receives every `Event` (started, succeeded,
retrying, failed, lease lost, released) with timings, for the program's
own counters; `admin::counts` gives each queue's depth by state.

## Administration

`sokkel_jobs::admin`: `list` (by state, queue, kind, paged), `get`, `retry`
(failed or cancelled), `cancel` (queued or running), `purge` (finished jobs
older than an age), `counts`, `schedules`, `unschedule`. Each takes an
executor, so an operator's action can share a transaction with its audit
record.

## Guarantees, and their limits

- **At least once.** A worker that dies after the work but before
  recording it leaves the job to run again: handlers must be idempotent.
  For work in the same database, `JobContext::complete(&mut tx)` marks the
  job done in the handler's own transaction: the work and its completion
  commit together.
- **One claim at a time** per job, until its lease runs out or it is
  cancelled. The earlier attempt's handler is told to stop, not killed, so
  two attempts can overlap for a while; only the current claim (each has
  its own token) can record an outcome. Leases follow the database's clock.
- **Exactly when the transaction commits**, for jobs enqueued in it.
- **Unique keys** de-duplicate against queued and running jobs of the same
  kind, not finished ones.
- **Order:** higher priority, then earlier `run_at`, among due jobs of a
  queue; jobs running at once finish in any order.
- **Cost:** a few short statements per job; finished jobs stay until
  purged.

## Testing

`Worker::drain()` runs every due job and returns how many ran: enqueue,
drain, check, with no background tasks or sleeps. With `#[sqlx::test]`,
pass `migrator = "sokkel_jobs::MIGRATOR"`, or run
`sokkel_jobs::MIGRATOR.run(&pool)` first in a test that uses the
application's migrator. Make a job for later due with
`UPDATE sokkel_jobs SET run_at = now()`.

The crate's own tests run against a real Postgres, a fresh database each:
`DATABASE_URL=postgres://... cargo test -p sokkel-jobs`.

## Examples

Runnable programs in [`examples/`](examples), each with `DATABASE_URL`
pointing at a database it may create tables in:

| Example | Shows |
|---|---|
| `worker` | A worker process: two kinds, shared state, two queues, Ctrl-C |
| `enqueue` | The outbox, a rolled-back transaction, delays, unique keys, listing |
| `schedule` | An interval and a cron schedule, shared by several processes |
| `retries` | Backoff, retry after, giving up, retrying by hand |

## Dependencies

sqlx (Postgres, Tokio), tokio, serde and serde_json, tracing, uuid, and
chrono for timestamps and cron.

## Not included

Possible later work: jobs that wait for other jobs, rate limits per queue
across workers, pausing a queue, unique keys over finished jobs, time zones
for cron, and a history of every attempt (only the last error is kept).
