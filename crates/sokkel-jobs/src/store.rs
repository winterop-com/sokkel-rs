//! The worker's SQL: claiming, finishing, leases and schedules. Every
//! statement is short, and none is held open while a handler runs.

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::{PgExecutor, PgPool, Row};
use uuid::Uuid;

use crate::schedule::Schedule;

/// The channel the table's trigger notifies when a job is queued.
pub(crate) const CHANNEL: &str = "sokkel_jobs";

/// A duration as Postgres takes it for an `interval`: whole microseconds.
pub(crate) fn interval(duration: Duration) -> Duration {
    Duration::from_micros(u64::try_from(duration.as_micros()).unwrap_or(u64::MAX / 1000))
}

/// A job a worker claimed, holding its lease.
#[derive(Debug)]
pub(crate) struct Claimed {
    pub(crate) id: Uuid,
    pub(crate) queue: String,
    pub(crate) kind: String,
    pub(crate) payload: serde_json::Value,
    pub(crate) attempt: i32,
    pub(crate) max_attempts: i32,
    /// The claim's token: new with each claim, so a write from an earlier
    /// claim of the same job (still running after its lease was lost)
    /// never matches.
    pub(crate) lease_id: Uuid,
}

/// Claim up to `limit` due jobs of the given kinds from one queue, in
/// priority order, skipping rows another worker is claiming.
pub(crate) async fn claim(
    pool: &PgPool,
    queue: &str,
    kinds: &[String],
    limit: usize,
    worker: &str,
    lease: Duration,
) -> Result<Vec<Claimed>, sqlx::Error> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = sqlx::query(
        "UPDATE sokkel_jobs AS j
         SET state = 'running', attempts = j.attempts + 1, locked_by = $4,
             lease_id = gen_random_uuid(),
             locked_until = now() + $5, started_at = now(), updated_at = now()
         FROM (
             SELECT id FROM sokkel_jobs
             WHERE state = 'queued' AND queue = $1 AND kind = ANY($2) AND run_at <= now()
             ORDER BY priority DESC, run_at, id
             LIMIT $3
             FOR UPDATE SKIP LOCKED
         ) AS next
         WHERE j.id = next.id
         RETURNING j.id, j.queue, j.kind, j.payload, j.attempts, j.max_attempts, j.lease_id",
    )
    .bind(queue)
    .bind(kinds)
    .bind(limit)
    .bind(worker)
    .bind(interval(lease))
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(Claimed {
                id: row.try_get("id")?,
                queue: row.try_get("queue")?,
                kind: row.try_get("kind")?,
                payload: row.try_get("payload")?,
                attempt: row.try_get("attempts")?,
                max_attempts: row.try_get("max_attempts")?,
                lease_id: row.try_get("lease_id")?,
            })
        })
        .collect()
}

/// Mark a job done, if the claim still holds it.
pub(crate) async fn complete(
    executor: impl PgExecutor<'_>,
    id: Uuid,
    lease_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query(
        "UPDATE sokkel_jobs
         SET state = 'done', finished_at = now(), updated_at = now(),
             locked_by = NULL, locked_until = NULL, lease_id = NULL
         WHERE id = $1 AND state = 'running' AND lease_id = $2",
    )
    .bind(id)
    .bind(lease_id)
    .execute(executor)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// What became of a failed attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AfterFailure {
    /// Queued again, to run after the delay.
    Retrying,
    /// Out of attempts, or given up: failed for good.
    Failed,
    /// No longer this worker's job; nothing was written.
    NotHeld,
}

/// Record a failed attempt: queued again after `delay` while attempts are
/// left and the handler did not give up, failed otherwise. Postgres text
/// cannot have a NUL, so each NUL in `error` is stored as U+FFFD.
pub(crate) async fn fail(
    pool: &PgPool,
    claimed: &Claimed,
    error: &str,
    give_up: bool,
    delay: Duration,
) -> Result<AfterFailure, sqlx::Error> {
    let row = sqlx::query(
        "UPDATE sokkel_jobs
         SET state = CASE WHEN $3 OR attempts >= max_attempts THEN 'failed' ELSE 'queued' END,
             run_at = CASE WHEN $3 OR attempts >= max_attempts THEN run_at ELSE now() + $4 END,
             finished_at = CASE WHEN $3 OR attempts >= max_attempts THEN now() END,
             last_error = $5, locked_by = NULL, locked_until = NULL, lease_id = NULL,
             updated_at = now()
         WHERE id = $1 AND state = 'running' AND lease_id = $2
         RETURNING state",
    )
    .bind(claimed.id)
    .bind(claimed.lease_id)
    .bind(give_up)
    .bind(interval(delay))
    .bind(error.replace('\0', "\u{fffd}"))
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        None => AfterFailure::NotHeld,
        Some(row) if row.try_get::<String, _>("state")? == "failed" => AfterFailure::Failed,
        Some(_) => AfterFailure::Retrying,
    })
}

/// Extend a running job's lease. `false` when the job is no longer this
/// attempt's: cancelled, finished, or taken back after its lease ran out.
pub(crate) async fn renew(
    pool: &PgPool,
    claimed: &Claimed,
    lease: Duration,
) -> Result<bool, sqlx::Error> {
    let renewed = sqlx::query(
        "UPDATE sokkel_jobs SET locked_until = now() + $3, updated_at = now()
         WHERE id = $1 AND state = 'running' AND lease_id = $2",
    )
    .bind(claimed.id)
    .bind(claimed.lease_id)
    .bind(interval(lease))
    .execute(pool)
    .await?;
    Ok(renewed.rows_affected() == 1)
}

/// Whether a job is done.
pub(crate) async fn is_done(pool: &PgPool, id: Uuid) -> Result<bool, sqlx::Error> {
    let done: Option<bool> =
        sqlx::query_scalar("SELECT state = 'done' FROM sokkel_jobs WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(done.unwrap_or(false))
}

/// Put jobs a stopping worker did not finish back in their queue, as if
/// the attempt had not started.
pub(crate) async fn release(pool: &PgPool, leases: &[Uuid]) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "UPDATE sokkel_jobs
         SET state = 'queued', attempts = greatest(attempts - 1, 0), run_at = now(),
             locked_by = NULL, locked_until = NULL, lease_id = NULL, updated_at = now()
         WHERE lease_id = ANY($1) AND state = 'running'
         RETURNING id",
    )
    .bind(leases)
    .fetch_all(pool)
    .await
}

/// Take back jobs whose lease ran out (their worker died or lost the
/// database): queued again at once, or failed when that was their last
/// attempt. The attempt that died counts.
pub(crate) async fn recover_expired(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let recovered = sqlx::query(
        "UPDATE sokkel_jobs
         SET state = CASE WHEN attempts >= max_attempts THEN 'failed' ELSE 'queued' END,
             finished_at = CASE WHEN attempts >= max_attempts THEN now() END,
             last_error = 'lease expired: worker ' || coalesce(locked_by, '?')
                 || ' stopped renewing it',
             run_at = now(), locked_by = NULL, locked_until = NULL, lease_id = NULL,
             updated_at = now()
         WHERE id IN (
             SELECT id FROM sokkel_jobs
             WHERE state = 'running' AND locked_until < now()
             FOR UPDATE SKIP LOCKED
         )",
    )
    .execute(pool)
    .await?;
    Ok(recovered.rows_affected())
}

/// How long until the next queued job of these kinds in this queue is due:
/// zero or less when one is due now, `None` when there is none.
pub(crate) async fn next_due(
    pool: &PgPool,
    queue: &str,
    kinds: &[String],
) -> Result<Option<f64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT extract(epoch FROM min(run_at) - now())::float8 FROM sokkel_jobs
         WHERE state = 'queued' AND queue = $1 AND kind = ANY($2)",
    )
    .bind(queue)
    .bind(kinds)
    .fetch_one(pool)
    .await
}

/// A recurring job as declared by a worker.
#[derive(Debug, Clone)]
pub(crate) struct Declared {
    pub(crate) name: String,
    pub(crate) schedule: Schedule,
    pub(crate) kind: &'static str,
    pub(crate) queue: &'static str,
    pub(crate) payload: serde_json::Value,
    pub(crate) priority: i32,
    pub(crate) max_attempts: i32,
}

/// Write a declared schedule, keeping its next run unless its timing
/// changed.
pub(crate) async fn declare(pool: &PgPool, declared: &Declared) -> Result<(), crate::Error> {
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT now()").fetch_one(pool).await?;
    let first = declared
        .schedule
        .next_after(now)
        .ok_or_else(|| crate::Error::Schedule {
            spec: declared.schedule.to_string(),
            reason: "it never runs".into(),
        })?;
    sqlx::query(
        "INSERT INTO sokkel_jobs_schedules
             (name, spec, kind, queue, payload, priority, max_attempts, next_run_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (name) DO UPDATE SET
             spec = excluded.spec, kind = excluded.kind, queue = excluded.queue,
             payload = excluded.payload, priority = excluded.priority,
             max_attempts = excluded.max_attempts,
             next_run_at = CASE WHEN sokkel_jobs_schedules.spec = excluded.spec
                 THEN sokkel_jobs_schedules.next_run_at ELSE excluded.next_run_at END,
             updated_at = now()",
    )
    .bind(&declared.name)
    .bind(declared.schedule.to_string())
    .bind(declared.kind)
    .bind(declared.queue)
    .bind(&declared.payload)
    .bind(declared.priority)
    .bind(declared.max_attempts)
    .bind(first)
    .execute(pool)
    .await?;
    Ok(())
}

/// Enqueue the due run of every schedule, and move each to its next run,
/// in one transaction. Schedules another worker is handling are skipped,
/// and each run's job carries the key `name@time`, so no run is enqueued
/// twice. Runs missed while no worker was up collapse into one.
pub(crate) async fn enqueue_due_schedules(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *tx)
        .await?;
    let due = sqlx::query(
        "SELECT name, spec, kind, queue, payload, priority, max_attempts, next_run_at
         FROM sokkel_jobs_schedules
         WHERE next_run_at <= now()
         ORDER BY next_run_at
         FOR UPDATE SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut enqueued = 0;
    for row in &due {
        let name: String = row.try_get("name")?;
        let spec: String = row.try_get("spec")?;
        let run_at: DateTime<Utc> = row.try_get("next_run_at")?;
        let Ok(schedule) = spec.parse::<Schedule>() else {
            tracing::warn!(schedule = %name, %spec, "skipping a schedule that does not parse");
            continue;
        };
        let key = format!("{name}@{}", run_at.to_rfc3339());
        let inserted = sqlx::query(
            "INSERT INTO sokkel_jobs
                 (id, queue, kind, payload, priority, run_at, max_attempts, unique_key)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (kind, unique_key)
                 WHERE unique_key IS NOT NULL AND state IN ('queued', 'running')
                 DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(row.try_get::<String, _>("queue")?)
        .bind(row.try_get::<String, _>("kind")?)
        .bind(row.try_get::<serde_json::Value, _>("payload")?)
        .bind(row.try_get::<i32, _>("priority")?)
        .bind(run_at)
        .bind(row.try_get::<i32, _>("max_attempts")?)
        .bind(&key)
        .execute(&mut *tx)
        .await?;
        enqueued += inserted.rows_affected();
        // A schedule that never runs again (a cron date that does not
        // come) is parked a century ahead rather than retried each tick.
        let next = schedule
            .next_after(run_at.max(now))
            .unwrap_or_else(|| now + chrono::Duration::days(36_500));
        sqlx::query("UPDATE sokkel_jobs_schedules SET next_run_at = $2 WHERE name = $1")
            .bind(&name)
            .bind(next)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(enqueued)
}

/// How long until the next schedule is due, if there is one.
pub(crate) async fn next_schedule_due(pool: &PgPool) -> Result<Option<f64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT extract(epoch FROM min(next_run_at) - now())::float8 FROM sokkel_jobs_schedules",
    )
    .fetch_one(pool)
    .await
}
