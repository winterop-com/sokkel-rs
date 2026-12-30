//! Failing jobs: backoff, retry after, giving up, panics, payloads that do
//! not decode, and the last attempt.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use common::{Flaky, Probe, job, make_due};
use sokkel_jobs::{Event, Job, State, Worker, enqueue};
use sqlx::PgPool;

fn worker(pool: &PgPool, probe: &Probe) -> Worker<Probe> {
    Worker::new(pool.clone(), probe.clone()).register::<Flaky>()
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_failing_job_backs_off_then_fails_on_its_last_attempt(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Flaky::UntilAttempt(99)).await.unwrap().id();

    // Flaky's backoff: 10 s doubling, so 5-10 s after the first attempt
    // and 10-20 s after the second.
    for (attempt, (low, high)) in [(1, (5, 10)), (2, (10, 20))] {
        let before = Utc::now();
        assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 1);
        let after = Utc::now();
        let stored = job(&pool, id).await;
        assert_eq!(stored.state, State::Queued);
        assert_eq!(stored.attempts, attempt);
        assert_eq!(stored.last_error.as_deref(), Some("not yet"));
        assert!(stored.locked_by.is_none());
        let earliest = before + chrono::Duration::seconds(low) - chrono::Duration::milliseconds(50);
        let latest = after + chrono::Duration::seconds(high) + chrono::Duration::milliseconds(50);
        assert!(
            stored.run_at >= earliest && stored.run_at <= latest,
            "attempt {attempt}: run_at {} not within {earliest}..{latest}",
            stored.run_at
        );
        // Not due yet.
        assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 0);
        make_due(&pool, id).await;
    }

    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 1);
    let failed = job(&pool, id).await;
    assert_eq!(failed.state, State::Failed);
    assert_eq!(failed.attempts, Flaky::MAX_ATTEMPTS);
    assert!(failed.finished_at.is_some());
    assert_eq!(
        probe.runs.lock().unwrap().as_slice(),
        &[(id, 1), (id, 2), (id, 3)]
    );
    // Failed jobs stay failed.
    make_due(&pool, id).await;
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 0);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_job_that_succeeds_on_a_retry_is_done(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Flaky::UntilAttempt(2)).await.unwrap().id();
    worker(&pool, &probe).drain().await.unwrap();
    make_due(&pool, id).await;
    worker(&pool, &probe).drain().await.unwrap();
    let done = job(&pool, id).await;
    assert_eq!((done.state, done.attempts), (State::Done, 2));
    // The error of the failed attempt is kept.
    assert_eq!(done.last_error.as_deref(), Some("not yet"));
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_handler_can_name_the_wait(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Flaky::RetryAfter(300)).await.unwrap().id();
    let before = Utc::now();
    worker(&pool, &probe).drain().await.unwrap();
    let stored = job(&pool, id).await;
    assert_eq!(stored.state, State::Queued);
    let wait = stored.run_at - before;
    assert!(
        wait >= chrono::Duration::seconds(299) && wait <= chrono::Duration::seconds(302),
        "{wait}"
    );
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_handler_that_gives_up_fails_at_once(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Flaky::GiveUp).await.unwrap().id();
    worker(&pool, &probe).drain().await.unwrap();
    let failed = job(&pool, id).await;
    assert_eq!((failed.state, failed.attempts), (State::Failed, 1));
    assert_eq!(failed.last_error.as_deref(), Some("no such thing"));
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_panic_is_a_failed_attempt_and_the_worker_carries_on(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Flaky::Panic).await.unwrap().id();
    let fine = enqueue(&pool, Flaky::UntilAttempt(1)).await.unwrap().id();
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 2);
    let panicked = job(&pool, id).await;
    assert_eq!((panicked.state, panicked.attempts), (State::Queued, 1));
    assert_eq!(
        panicked.last_error.as_deref(),
        Some("the handler panicked: the handler broke")
    );
    assert_eq!(job(&pool, fine).await.state, State::Done);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_payload_that_does_not_decode_fails_at_once(pool: PgPool) {
    let probe = Probe::default();
    let id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO sokkel_jobs (id, queue, kind, payload, max_attempts)
         VALUES ($1, 'default', 'flaky', '{\"Nonsense\": 1}', 5)",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    worker(&pool, &probe).drain().await.unwrap();
    let failed = job(&pool, id).await;
    assert_eq!((failed.state, failed.attempts), (State::Failed, 1));
    assert!(
        failed
            .last_error
            .unwrap()
            .starts_with("the payload does not decode as flaky"),
    );
    assert_eq!(probe.count(), 0);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn events_report_each_outcome(pool: PgPool) {
    let probe = Probe::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    enqueue(&pool, Flaky::UntilAttempt(1)).await.unwrap();
    enqueue(&pool, Flaky::UntilAttempt(2)).await.unwrap();
    enqueue(&pool, Flaky::GiveUp).await.unwrap();
    worker(&pool, &probe)
        .on_event(move |event| {
            let name = match event {
                Event::Started { .. } => "started",
                Event::Succeeded { .. } => "succeeded",
                Event::Retrying { delay, .. } => {
                    assert!(*delay >= Duration::from_secs(5));
                    "retrying"
                }
                Event::Failed { error, .. } => {
                    assert_eq!(*error, "no such thing");
                    "failed"
                }
                _ => "other",
            };
            assert_eq!(event.job().kind, "flaky");
            log.lock().unwrap().push(name);
        })
        .drain()
        .await
        .unwrap();
    let mut seen = seen.lock().unwrap().clone();
    seen.sort_unstable();
    assert_eq!(
        seen,
        [
            "failed",
            "retrying",
            "started",
            "started",
            "started",
            "succeeded"
        ]
    );
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_handler_that_panics_before_its_future_is_a_failed_attempt(pool: PgPool) {
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Early;
    impl Job for Early {
        const KIND: &'static str = "early";
        type State = Probe;
        #[allow(unreachable_code, clippy::manual_async_fn)]
        fn run(
            self,
            _cx: sokkel_jobs::JobContext<Probe>,
        ) -> impl std::future::Future<Output = Result<(), sokkel_jobs::JobError>> + Send {
            panic!("broke early");
            async { Ok(()) }
        }
    }

    let id = enqueue(&pool, Early).await.unwrap().id();
    let ran = Worker::new(pool.clone(), Probe::default())
        .register::<Early>()
        .drain()
        .await
        .unwrap();
    assert_eq!(ran, 1);
    let stored = job(&pool, id).await;
    assert_eq!((stored.state, stored.attempts), (State::Queued, 1));
    assert_eq!(
        stored.last_error.as_deref(),
        Some("the handler panicked: broke early")
    );
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn an_error_with_a_nul_is_recorded(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Flaky::GiveUpWithNul).await.unwrap().id();
    worker(&pool, &probe).drain().await.unwrap();
    let failed = job(&pool, id).await;
    assert_eq!((failed.state, failed.attempts), (State::Failed, 1));
    assert_eq!(failed.last_error.as_deref(), Some("no\u{fffd}such"));
}
