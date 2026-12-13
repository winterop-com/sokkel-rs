//! Recurring jobs: declared, enqueued once per run however many workers
//! there are, missed runs collapsed, and removed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, Utc};
use common::{Noop, Probe, big_pool, count};
use sokkel_jobs::{Schedule, State, Worker, admin};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

fn hourly(pool: &PgPool, probe: &Probe) -> Worker<Probe> {
    Worker::new(pool.clone(), probe.clone())
        .register::<Noop>()
        .schedule(
            "hourly",
            Schedule::every(Duration::from_secs(3600)),
            Noop { n: 7 },
        )
}

/// Move a schedule's next run into the past, as if its time had come.
async fn make_due(pool: &PgPool, name: &str, ago: &str) {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE sokkel_jobs_schedules SET next_run_at = date_trunc('hour', now()) - interval '{ago}'
         WHERE name = $1"
    )))
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_schedule_is_declared_with_its_next_run(pool: PgPool) {
    let probe = Probe::default();
    let before = Utc::now();
    assert_eq!(hourly(&pool, &probe).drain().await.unwrap(), 0);
    let schedules = admin::schedules(&pool).await.unwrap();
    assert_eq!(schedules.len(), 1);
    let s = &schedules[0];
    assert_eq!(
        (s.name.as_str(), s.spec.as_str()),
        ("hourly", "every 3600s")
    );
    assert_eq!((s.kind.as_str(), s.queue.as_str()), ("noop", "default"));
    let next_hour = Schedule::every(Duration::from_secs(3600))
        .next_after(before)
        .unwrap();
    assert_eq!(s.next_run_at, next_hour);

    // Declaring it again keeps its next run; a new timing replaces it.
    sqlx::query("UPDATE sokkel_jobs_schedules SET next_run_at = next_run_at + interval '1 minute'")
        .execute(&pool)
        .await
        .unwrap();
    hourly(&pool, &probe).drain().await.unwrap();
    let kept = admin::schedules(&pool).await.unwrap()[0].next_run_at;
    assert_eq!(kept, next_hour + chrono::Duration::minutes(1));

    Worker::new(pool.clone(), probe.clone())
        .schedule(
            "hourly",
            Schedule::cron("0 3 * * *").unwrap(),
            Noop { n: 7 },
        )
        .drain()
        .await
        .unwrap();
    let changed = &admin::schedules(&pool).await.unwrap()[0];
    assert_eq!(changed.spec, "cron 0 3 * * *");
    assert_eq!(changed.next_run_at.format("%H:%M").to_string(), "03:00");
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_due_run_is_enqueued_once_by_racing_workers(pool: PgPool) {
    let probe = Probe::default();
    hourly(&pool, &probe).drain().await.unwrap();
    make_due(&pool, "hourly", "0 hours").await;

    // Eight workers at once, twice over.
    for _ in 0..2 {
        let drains: Vec<_> = (0..8)
            .map(|_| {
                let worker = hourly(&pool, &probe);
                tokio::spawn(async move { worker.drain().await.unwrap() })
            })
            .collect();
        for drain in drains {
            drain.await.unwrap();
        }
    }

    assert_eq!(probe.count(), 1);
    let keys: Vec<Option<String>> = sqlx::query_scalar("SELECT unique_key FROM sokkel_jobs")
        .fetch_all(&pool)
        .await
        .unwrap();
    let slot: DateTime<Utc> = sqlx::query_scalar("SELECT date_trunc('hour', now())")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(keys, [Some(format!("hourly@{}", slot.to_rfc3339()))]);
    let next = admin::schedules(&pool).await.unwrap()[0].next_run_at;
    assert_eq!(next, slot + chrono::Duration::hours(1));
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn runs_missed_while_no_worker_was_up_collapse_into_one(pool: PgPool) {
    let probe = Probe::default();
    hourly(&pool, &probe).drain().await.unwrap();
    make_due(&pool, "hourly", "5 hours").await;
    hourly(&pool, &probe).drain().await.unwrap();
    hourly(&pool, &probe).drain().await.unwrap();
    assert_eq!(probe.count(), 1);
    let next = admin::schedules(&pool).await.unwrap()[0].next_run_at;
    assert!(next > Utc::now());
    assert!(next <= Utc::now() + chrono::Duration::hours(1));
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn running_workers_do_not_double_a_frequent_schedule(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = big_pool(options).await;
    let probe = Probe::default();
    let every = Schedule::every(Duration::from_millis(200));
    let began = std::time::Instant::now();
    let mut running = Vec::new();
    for name in ["a", "b", "c"] {
        running.push(
            Worker::new(pool.clone(), probe.clone())
                .name(name)
                .register::<Noop>()
                .schedule("often", every.clone(), Noop { n: 1 })
                .poll_interval(Duration::from_millis(30))
                .start()
                .await
                .unwrap(),
        );
    }
    tokio::time::sleep(Duration::from_millis(1100)).await;
    for w in running {
        w.shutdown().await.unwrap();
    }
    let elapsed = began.elapsed();

    let keys: Vec<String> = sqlx::query_scalar("SELECT unique_key FROM sokkel_jobs")
        .fetch_all(&pool)
        .await
        .unwrap();
    let distinct: HashSet<&String> = keys.iter().collect();
    assert_eq!(
        distinct.len(),
        keys.len(),
        "a run was enqueued twice: {keys:?}"
    );
    // One run per 200 ms slot the workers were up for, at most; at
    // least a few. (Exact counts would depend on the machine's load.)
    let slots = usize::try_from(elapsed.as_millis() / 200).unwrap() + 1;
    assert!(
        keys.len() >= 3 && keys.len() <= slots,
        "{} runs in {elapsed:?}",
        keys.len()
    );
    let ran: HashSet<_> = probe.ids().into_iter().collect();
    assert_eq!(ran.len(), probe.count(), "a job ran twice");
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn an_unscheduled_job_is_enqueued_no_more(pool: PgPool) {
    let probe = Probe::default();
    hourly(&pool, &probe).drain().await.unwrap();
    assert!(admin::unschedule(&pool, "hourly").await.unwrap());
    assert!(!admin::unschedule(&pool, "hourly").await.unwrap());
    assert!(admin::schedules(&pool).await.unwrap().is_empty());
    Worker::new(pool.clone(), probe.clone())
        .register::<Noop>()
        .drain()
        .await
        .unwrap();
    assert_eq!(count(&pool, State::Queued).await, 0);
}
