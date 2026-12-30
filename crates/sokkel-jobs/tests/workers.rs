//! Running workers: several at once, leases, waking on NOTIFY, cancelling,
//! and shutting down.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Noop, Probe, Sleep, big_pool, count, job};
use sokkel_jobs::{Enqueue, Event, State, Worker, admin, enqueue};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

fn worker(pool: &PgPool, probe: &Probe) -> Worker<Probe> {
    Worker::new(pool.clone(), probe.clone())
        .register::<Noop>()
        .register::<Sleep>()
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn two_workers_never_run_the_same_job(_: PgPoolOptions, options: PgConnectOptions) {
    let pool = big_pool(options).await;
    let probe = Probe::default();
    let workers = [
        worker(&pool, &probe).name("a").queue("default", 4),
        worker(&pool, &probe).name("b").queue("default", 4),
    ];
    let mut running = Vec::new();
    for w in workers {
        running.push(
            w.poll_interval(Duration::from_millis(50))
                .start()
                .await
                .unwrap(),
        );
    }
    let mut tx = pool.begin().await.unwrap();
    for n in 0..300 {
        enqueue(&mut *tx, Noop { n }).await.unwrap();
    }
    tx.commit().await.unwrap();

    probe.wait_for(300).await;
    for w in running {
        w.shutdown().await.unwrap();
    }
    let ids = probe.ids();
    let unique: HashSet<_> = ids.iter().collect();
    assert_eq!(ids.len(), 300, "some jobs ran twice");
    assert_eq!(unique.len(), 300);
    assert_eq!(count(&pool, State::Done).await, 300);
    let by: Vec<String> =
        sqlx::query_scalar("SELECT locked_by FROM sokkel_jobs WHERE locked_by IS NOT NULL")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(by.is_empty(), "leases left behind: {by:?}");
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn concurrency_limits_jobs_running_at_once(pool: PgPool) {
    let probe = Probe::default();
    let peak = Arc::new(Mutex::new((0u32, 0u32)));
    let tally = Arc::clone(&peak);
    for _ in 0..6 {
        enqueue(
            &pool,
            Sleep {
                millis: 100,
                cooperative: false,
            },
        )
        .await
        .unwrap();
    }
    let running = worker(&pool, &probe)
        .queue("default", 2)
        .poll_interval(Duration::from_millis(50))
        .on_event(move |event| {
            let mut t = tally.lock().unwrap();
            match event {
                Event::Started { .. } => {
                    t.0 += 1;
                    t.1 = t.1.max(t.0);
                }
                Event::Succeeded { .. } => t.0 -= 1,
                _ => {}
            }
        })
        .start()
        .await
        .unwrap();
    probe.wait_for(6).await;
    running.shutdown().await.unwrap();
    assert_eq!(peak.lock().unwrap().1, 2);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn notify_wakes_an_idle_worker_long_before_it_would_poll(pool: PgPool) {
    let probe = Probe::default();
    let running = worker(&pool, &probe)
        .poll_interval(Duration::from_secs(60))
        .start()
        .await
        .unwrap();
    // Let it go idle first.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = std::time::Instant::now();
    enqueue(&pool, Noop { n: 1 }).await.unwrap();
    probe.wait_for(1).await;
    assert!(started.elapsed() < Duration::from_secs(5));

    // A job for later runs when it is due, without a poll either.
    let started = std::time::Instant::now();
    Enqueue::new(Noop { n: 2 })
        .delay(Duration::from_millis(300))
        .execute(&pool)
        .await
        .unwrap();
    probe.wait_for(2).await;
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(250), "{waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    running.shutdown().await.unwrap();
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_job_whose_worker_died_runs_again(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Noop { n: 1 }).await.unwrap().id();
    let last = Enqueue::new(Noop { n: 2 })
        .max_attempts(1)
        .execute(&pool)
        .await
        .unwrap()
        .id();
    // A worker claimed both, then died: its leases ran out.
    sqlx::query(
        "UPDATE sokkel_jobs SET state = 'running', attempts = 1, locked_by = 'gone',
             locked_until = now() - interval '1 second'",
    )
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 1);
    let rerun = job(&pool, id).await;
    assert_eq!((rerun.state, rerun.attempts), (State::Done, 2));
    assert_eq!(
        rerun.last_error.as_deref(),
        Some("lease expired: worker gone stopped renewing it")
    );
    // It was the last attempt of the other: failed, not run again.
    let failed = job(&pool, last).await;
    assert_eq!((failed.state, failed.attempts), (State::Failed, 1));
    assert_eq!(probe.ids(), [id]);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_live_lease_is_not_taken(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Noop { n: 1 }).await.unwrap().id();
    sqlx::query(
        "UPDATE sokkel_jobs SET state = 'running', attempts = 1, locked_by = 'busy',
             locked_until = now() + interval '1 minute'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 0);
    assert_eq!(job(&pool, id).await.locked_by.as_deref(), Some("busy"));
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_long_job_keeps_its_lease_while_others_look_for_expired_ones(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = big_pool(options).await;
    let probe = Probe::default();
    // The job runs for over three leases; the lease is renewed every third. It is long enough that a
    // busy machine can stop the worker for a second and not lose it.
    let lease = Duration::from_millis(1500);
    let a = worker(&pool, &probe)
        .name("a")
        .lease(lease)
        .poll_interval(Duration::from_millis(50))
        .start()
        .await
        .unwrap();
    let id = enqueue(
        &pool,
        Sleep {
            millis: 5000,
            cooperative: false,
        },
    )
    .await
    .unwrap()
    .id();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let b = worker(&pool, &probe)
        .name("b")
        .lease(lease)
        .poll_interval(Duration::from_millis(50))
        .start()
        .await
        .unwrap();
    probe.wait_for(1).await;
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
    let done = job(&pool, id).await;
    assert_eq!((done.state, done.attempts), (State::Done, 1));
    assert_eq!(probe.count(), 1);
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn shutdown_waits_for_running_jobs(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(
        &pool,
        Sleep {
            millis: 300,
            cooperative: false,
        },
    )
    .await
    .unwrap()
    .id();
    let running = worker(&pool, &probe)
        .shutdown_timeout(Duration::from_secs(10))
        .start()
        .await
        .unwrap();
    for _ in 0..500 {
        if job(&pool, id).await.state == State::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    running.shutdown().await.unwrap();
    assert_eq!(job(&pool, id).await.state, State::Done);
    assert_eq!(probe.count(), 1);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn shutdown_releases_jobs_that_run_past_the_timeout(pool: PgPool) {
    let probe = Probe::default();
    let released = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&released);
    let stubborn = enqueue(
        &pool,
        Sleep {
            millis: 60_000,
            cooperative: false,
        },
    )
    .await
    .unwrap()
    .id();
    let polite = enqueue(
        &pool,
        Sleep {
            millis: 60_000,
            cooperative: true,
        },
    )
    .await
    .unwrap()
    .id();
    let running = worker(&pool, &probe)
        .shutdown_timeout(Duration::from_millis(300))
        .on_event(move |event| {
            if let Event::Released { job } = event {
                log.lock().unwrap().push(job.id);
            }
        })
        .start()
        .await
        .unwrap();
    for _ in 0..500 {
        if common::count(&pool, State::Running).await == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    running.shutdown().await.unwrap();

    // The cooperative one stopped when asked, and is retried as a failure.
    assert_eq!(probe.stopped.load(Ordering::SeqCst), 1);
    let stopped = job(&pool, polite).await;
    assert_eq!((stopped.state, stopped.attempts), (State::Queued, 1));
    assert_eq!(stopped.last_error.as_deref(), Some("asked to stop"));
    // The other was aborted and put back as it was before.
    let put_back = job(&pool, stubborn).await;
    assert_eq!((put_back.state, put_back.attempts), (State::Queued, 0));
    assert!(put_back.locked_by.is_none());
    assert_eq!(released.lock().unwrap().as_slice(), &[stubborn]);
    assert_eq!(probe.count(), 0);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn cancelling_a_running_job_tells_its_handler(pool: PgPool) {
    let probe = Probe::default();
    let lost = Arc::new(Mutex::new(0));
    let count_lost = Arc::clone(&lost);
    let id = enqueue(
        &pool,
        Sleep {
            millis: 60_000,
            cooperative: true,
        },
    )
    .await
    .unwrap()
    .id();
    let running = worker(&pool, &probe)
        .lease(Duration::from_millis(150))
        .on_event(move |event| {
            if let Event::LeaseLost { .. } = event {
                *count_lost.lock().unwrap() += 1;
            }
        })
        .start()
        .await
        .unwrap();
    for _ in 0..500 {
        if job(&pool, id).await.state == State::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(admin::cancel(&pool, id).await.unwrap());
    for _ in 0..500 {
        if probe.stopped.load(Ordering::SeqCst) == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(probe.stopped.load(Ordering::SeqCst), 1);
    running.shutdown().await.unwrap();
    // What the handler returned was not recorded over the cancellation.
    let cancelled = job(&pool, id).await;
    assert_eq!(cancelled.state, State::Cancelled);
    assert!(cancelled.last_error.is_none());
    assert_eq!(*lost.lock().unwrap(), 1);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_stale_attempt_cannot_record_over_a_new_claim(pool: PgPool) {
    /// The first run succeeds late; the second gives up later still.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Slow;
    impl sokkel_jobs::Job for Slow {
        const KIND: &'static str = "slow";
        type State = Probe;
        async fn run(
            self,
            cx: sokkel_jobs::JobContext<Probe>,
        ) -> Result<(), sokkel_jobs::JobError> {
            let first = cx.state().count() == 0;
            cx.state().record(&cx);
            if first {
                tokio::time::sleep(Duration::from_millis(800)).await;
                Ok(())
            } else {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                Err(sokkel_jobs::JobError::give_up("second run"))
            }
        }
    }

    let probe = Probe::default();
    let id = enqueue(&pool, Slow).await.unwrap().id();
    let running = Worker::new(pool.clone(), probe.clone())
        .register::<Slow>()
        .start()
        .await
        .unwrap();
    probe.wait_for(1).await;
    // Cancelled and queued again while the first run goes on: the worker
    // claims it again at once, at the same attempt number.
    assert!(admin::cancel(&pool, id).await.unwrap());
    assert!(admin::retry(&pool, id).await.unwrap());
    probe.wait_for(2).await;
    assert_eq!(probe.ids(), [id, id]);
    // Shutting down waits for both runs.
    running.shutdown().await.unwrap();

    // The first run finished while the second held the job, and was not
    // recorded over it.
    let failed = job(&pool, id).await;
    assert_eq!(failed.state, State::Failed);
    assert_eq!(failed.last_error.as_deref(), Some("second run"));
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn shutdown_keeps_its_deadline_when_the_database_hangs(pool: PgPool) {
    let probe = Probe::default();
    // Another session holds the schedules: the worker's maintenance blocks.
    let mut lock = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE sokkel_jobs_schedules IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await
        .unwrap();
    let running = worker(&pool, &probe)
        .shutdown_timeout(Duration::from_millis(200))
        .start()
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = std::time::Instant::now();
    running.shutdown().await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
    lock.rollback().await.unwrap();
}
