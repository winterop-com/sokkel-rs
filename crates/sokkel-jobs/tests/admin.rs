//! The admin helpers: list, retry, cancel, purge and counts.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{Flaky, Noop, Probe, job};
use sokkel_jobs::admin::{self, Filter};
use sokkel_jobs::{Enqueue, State, Worker, enqueue};
use sqlx::PgPool;

fn worker(pool: &PgPool, probe: &Probe) -> Worker<Probe> {
    Worker::new(pool.clone(), probe.clone())
        .register::<Noop>()
        .register::<Flaky>()
        .queue("mail", 1)
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn list_filters_and_pages_newest_first(pool: PgPool) {
    let probe = Probe::default();
    let a = enqueue(&pool, Noop { n: 1 }).await.unwrap().id();
    let b = Enqueue::new(Noop { n: 2 })
        .queue("mail")
        .execute(&pool)
        .await
        .unwrap()
        .id();
    let c = enqueue(&pool, Flaky::GiveUp).await.unwrap().id();
    worker(&pool, &probe).drain().await.unwrap();
    let d = enqueue(&pool, Noop { n: 3 }).await.unwrap().id();

    let ids =
        |jobs: Vec<sokkel_jobs::JobRecord>| jobs.into_iter().map(|j| j.id).collect::<Vec<_>>();
    assert_eq!(
        ids(admin::list(&pool, &Filter::new()).await.unwrap()),
        [d, c, b, a]
    );
    assert_eq!(
        ids(admin::list(&pool, &Filter::new().state(State::Done))
            .await
            .unwrap()),
        [b, a]
    );
    assert_eq!(
        ids(admin::list(&pool, &Filter::new().queue("mail"))
            .await
            .unwrap()),
        [b]
    );
    assert_eq!(
        ids(
            admin::list(&pool, &Filter::new().kind("noop").state(State::Queued))
                .await
                .unwrap()
        ),
        [d]
    );
    assert_eq!(
        ids(admin::list(&pool, &Filter::new().limit(2).offset(1))
            .await
            .unwrap()),
        [c, b]
    );

    let counts: Vec<(String, State, i64)> = admin::counts(&pool)
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.queue, c.state, c.jobs))
        .collect();
    assert_eq!(
        counts,
        [
            ("default".into(), State::Done, 1),
            ("default".into(), State::Failed, 1),
            ("default".into(), State::Queued, 1),
            ("mail".into(), State::Done, 1),
        ]
    );
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_failed_job_can_be_retried(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Flaky::GiveUp).await.unwrap().id();
    worker(&pool, &probe).drain().await.unwrap();
    assert_eq!(job(&pool, id).await.state, State::Failed);

    assert!(admin::retry(&pool, id).await.unwrap());
    let queued = job(&pool, id).await;
    assert_eq!((queued.state, queued.attempts), (State::Queued, 0));
    assert!(queued.finished_at.is_none());
    assert_eq!(queued.last_error.as_deref(), Some("no such thing"));
    // Only failed and cancelled jobs.
    assert!(!admin::retry(&pool, id).await.unwrap());
    assert!(!admin::retry(&pool, uuid::Uuid::now_v7()).await.unwrap());

    worker(&pool, &probe).drain().await.unwrap();
    assert_eq!(probe.count(), 2);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn retrying_a_job_whose_key_is_taken_fails(pool: PgPool) {
    let probe = Probe::default();
    let id = Enqueue::new(Flaky::GiveUp)
        .unique_key("k")
        .execute(&pool)
        .await
        .unwrap()
        .id();
    worker(&pool, &probe).drain().await.unwrap();
    Enqueue::new(Flaky::GiveUp)
        .unique_key("k")
        .execute(&pool)
        .await
        .unwrap();
    assert!(admin::retry(&pool, id).await.is_err());
    assert_eq!(job(&pool, id).await.state, State::Failed);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_cancelled_job_does_not_run(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Noop { n: 1 }).await.unwrap().id();
    assert!(admin::cancel(&pool, id).await.unwrap());
    assert!(!admin::cancel(&pool, id).await.unwrap());
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 0);
    let cancelled = job(&pool, id).await;
    assert_eq!(cancelled.state, State::Cancelled);
    assert!(cancelled.finished_at.is_some());
    // And can be queued again.
    assert!(admin::retry(&pool, id).await.unwrap());
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 1);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn purge_deletes_old_finished_jobs_only(pool: PgPool) {
    let probe = Probe::default();
    let old = enqueue(&pool, Noop { n: 1 }).await.unwrap().id();
    let recent = enqueue(&pool, Noop { n: 2 }).await.unwrap().id();
    let failed = enqueue(&pool, Flaky::GiveUp).await.unwrap().id();
    worker(&pool, &probe).drain().await.unwrap();
    let queued = enqueue(&pool, Noop { n: 3 }).await.unwrap().id();
    sqlx::query(
        "UPDATE sokkel_jobs SET finished_at = now() - interval '8 days', created_at = now() - interval '9 days'
         WHERE id = ANY($1)",
    )
    .bind([old, failed, queued])
    .execute(&pool)
    .await
    .unwrap();

    let week = Duration::from_secs(7 * 24 * 3600);
    assert_eq!(admin::purge(&pool, State::Done, week).await.unwrap(), 1);
    assert_eq!(
        admin::purge(&pool, State::Queued, Duration::ZERO)
            .await
            .unwrap(),
        0
    );
    assert!(admin::get(&pool, old).await.unwrap().is_none());
    assert!(admin::get(&pool, recent).await.unwrap().is_some());
    assert!(admin::get(&pool, failed).await.unwrap().is_some());
    assert!(admin::get(&pool, queued).await.unwrap().is_some());
    assert_eq!(admin::purge(&pool, State::Failed, week).await.unwrap(), 1);
}
