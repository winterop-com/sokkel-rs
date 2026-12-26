# sokkel-jobs

A durable background job queue on Postgres, with no separate broker. Jobs are
rows. A program enqueues typed jobs, and can do this in its own transaction.
Workers in any number of processes claim the jobs with
`FOR UPDATE SKIP LOCKED` and run their handlers. They retry failures with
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
        .run(shutdown_signal())
        .await
}

/// Resolves at Ctrl-C, and at SIGTERM, which a container or a service
/// manager sends to stop a program.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
```

## How it works

- **A job is a row** in `sokkel_jobs`. It has:
  - an id (UUID v7), a queue, a kind, a JSON payload and a priority
  - `run_at`, the number of attempts and the maximum
  - a state (`queued`, `running`, `done`, `failed`, `cancelled`), the last
    error and timestamps
  - an optional unique key, and a lease (`locked_by`, `locked_until`)
- **Claiming** is one short
  `UPDATE ... WHERE id IN (SELECT ... FOR UPDATE SKIP LOCKED)`. A worker does
  not wait for a row that another worker claims: it skips the row. Thus workers
  never block each other and never claim the same job.
- **Handlers run outside any transaction** of the worker, so a long job holds
  no lock. The worker renews the lease of the job while the job runs. It
  records the outcome in one more short statement.
- **The jobs of a dead worker come back** when their lease runs out.
- **`LISTEN/NOTIFY` wakes idle workers** when a job is queued (at commit). A
  worker with nothing due sleeps until the next job for later is due. It also
  polls every few seconds in case a notification was lost.

## The tables

`sokkel_jobs::MIGRATOR` is a sqlx `Migrator` with the job tables, the trigger
and the indexes. It records what it ran in its own table,
`_sokkel_jobs_migrations`, so its versions never collide with the
application's migrations. Run both at start-up. If a later version changes the
tables, it adds a migration, and the same call applies it.

The SQL is in [`migrations/`](migrations). If a program needs one history, it
can copy the SQL into its own history and apply later changes by hand.

## Enqueueing, and the outbox

`enqueue` and `Enqueue::execute` take the pool, a connection, or the caller's
open transaction. With a transaction, the job exists exactly when the business
change commits. If the transaction rolls back, there is no job. This is the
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
cannot prove that their futures are `Send` on a borrowed connection. Where the
future must be `Send` (a web handler, a spawned task), use `enqueue_on` and
`Enqueue::execute_on`. They take the connection itself (`&mut *tx`):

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
| `unique_key` | none | Nothing is enqueued while a queued or running job of the kind holds the key |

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

`shutdown_signal` is the function from the quick start. It resolves at Ctrl-C and at SIGTERM.

A worker claims only the kinds that it registered, so workers with different
kinds can share a queue. After a worker starts, database errors are logged and
retried. They are never fatal.

## Failures and retries

A handler returns `Ok(())`, or a `JobError`:

| Error | Then |
|---|---|
| `?` on any error, or `JobError::retry(msg)` | Retry after the kind's `Backoff` |
| `JobError::retry_after(wait, msg)` | Retry after `wait` |
| `JobError::give_up(msg)` | Fail now |
| a panic | A failed attempt, retried |
| a payload that no longer decodes | Fail now |

The default backoff starts at two seconds and doubles, up to an hour. The wait
is a random value between half and all of that (jitter), so jobs that failed
together do not retry together. After `MAX_ATTEMPTS`, the job is `failed` and
kept, with its last error. It stays until `admin::retry` queues it again or
`admin::purge` deletes it.

## Recurring jobs

`Worker::schedule(name, schedule, job)` enqueues `job` on a `Schedule`:

- `Schedule::every(interval)` is aligned to the epoch, so hourly is on the
  hour.
- `Schedule::cron("m h dom mon dow")` is in UTC. It accepts `*`, numbers,
  ranges, steps, lists, and `@daily` and similar names.

Schedules are rows with their next run. Every worker enqueues the due runs of a
schedule in a transaction, which does these steps:

1. It locks the row of the schedule with `SKIP LOCKED`.
2. It inserts the job of the run with the unique key `name@time`.
3. It moves the schedule to its next run.

Thus each run is enqueued once, however many workers run. If runs were missed
while no worker was up, they become one run. `admin::unschedule` removes a
schedule.

## Leases and shutdown

A claimed job has a lease of 30 seconds by default. The worker renews it every
third of that time while the handler runs. If the worker dies, the lease runs
out and another worker takes the job back. The attempt counts.

A job can stop being the worker's while it runs, because it is cancelled or
its lease is lost. Then `JobContext::is_stopping()` becomes true, and the
outcome is not recorded.

`RunningWorker::shutdown` does these steps:

1. It stops claiming jobs.
2. It tells handlers to stop (the same `is_stopping()`, or
   `stopping().await`).
3. It waits up to the shutdown timeout.
4. It aborts what still runs and puts it back in its queue. The attempt does
   not count.

## Tracing and metrics

Each job runs in a `tracing` span `job` with `id`, `kind`, `queue` and
`attempt`. `Worker::on_event` receives every `Event` (started, succeeded,
retrying, failed, lease lost, released) with timings, for the program's own
counters. `admin::counts` gives the depth of each queue by state.

## Administration

`sokkel_jobs::admin` has:

- `list` (by state, queue, kind, paged) and `get`
- `retry` (failed or cancelled) and `cancel` (queued or running)
- `purge` (finished jobs older than an age)
- `counts`, `schedules` and `unschedule`

Each takes an executor, so the action of an operator can share a transaction
with its audit record.

## Guarantees, and their limits

- **At least once.** If a worker dies after the work but before it records the
  work, the job runs again: handlers must be idempotent. For work in the same
  database, `JobContext::complete(&mut tx)` marks the job done in the
  handler's own transaction. The work and its completion then commit together.
- **One claim at a time** per job, until its lease runs out or it is
  cancelled. The handler of the earlier attempt is told to stop, not killed,
  so two attempts can overlap for a while. Each claim has its own token, and
  only the current claim can record an outcome. Leases follow the database's
  clock.
- **Exactly when the transaction commits**, for jobs enqueued in it.
- **Unique keys** de-duplicate against queued and running jobs of the same
  kind, not finished ones.
- **Order:** higher priority, then earlier `run_at`, among the due jobs of a
  queue. Jobs that run at the same time finish in any order.
- **Cost:** a few short statements per job. Finished jobs stay until you purge
  them.

## Testing

`Worker::drain()` runs every due job and returns how many ran. A test can
enqueue, drain and check, with no background tasks or sleeps. With
`#[sqlx::test]`, pass `migrator = "sokkel_jobs::MIGRATOR"`. If the test uses the
application's migrator, run `sokkel_jobs::MIGRATOR.run(&pool)` first. To make a
job for later due, use `UPDATE sokkel_jobs SET run_at = now()`.

The crate's own tests run against a real Postgres, with a fresh database for
each: `DATABASE_URL=postgres://... cargo test -p sokkel-jobs`.

## Examples

These are runnable programs in [`examples/`](examples). For each, point
`DATABASE_URL` at a database in which it may create tables:

| Example | Shows |
|---|---|
| `worker` | A worker process: two kinds, shared state, two queues, a shutdown at Ctrl-C or SIGTERM |
| `enqueue` | The outbox, a rolled-back transaction, delays, unique keys, listing |
| `schedule` | An interval and a cron schedule, shared by several processes |
| `retries` | Backoff, retry after, giving up, retrying by hand |

## Dependencies

sqlx (Postgres, Tokio), tokio, serde and serde_json, tracing, uuid, and
chrono for timestamps and cron.

## Not included

Possible later work:

- jobs that wait for other jobs
- rate limits per queue across workers
- a pause for a queue
- unique keys over finished jobs
- time zones for cron
- a history of every attempt (only the last error is kept)
