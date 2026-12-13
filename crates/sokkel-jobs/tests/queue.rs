//! Enqueueing and running: a job's life from insert to done, unique keys,
//! jobs for later, and enqueueing inside the caller's transaction.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{Noop, Probe, count, job, make_due};
use sokkel_jobs::{Enqueue, Enqueued, Job, JobContext, JobError, State, Worker, admin, enqueue};
use sqlx::PgPool;

fn worker(pool: &PgPool, probe: &Probe) -> Worker<Probe> {
    Worker::new(pool.clone(), probe.clone()).register::<Noop>()
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_job_is_enqueued_claimed_and_done(pool: PgPool) {
    let probe = Probe::default();
    let id = enqueue(&pool, Noop { n: 1 }).await.unwrap();
    let Enqueued::New(id) = id else {
        panic!("not new: {id:?}")
    };
    let queued = job(&pool, id).await;
    assert_eq!(queued.state, State::Queued);
    assert_eq!(
        (queued.queue.as_str(), queued.kind.as_str()),
        ("default", "noop")
    );
    assert_eq!((queued.attempts, queued.max_attempts), (0, 20));
    assert_eq!(queued.payload_as::<Noop>().unwrap().n, 1);

    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 1);

    assert_eq!(probe.runs.lock().unwrap().as_slice(), &[(id, 1)]);
    let done = job(&pool, id).await;
    assert_eq!(done.state, State::Done);
    assert_eq!(done.attempts, 1);
    assert!(done.finished_at.is_some() && done.started_at.is_some());
    assert_eq!((done.locked_by, done.locked_until), (None, None));
    // Nothing left to do.
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 0);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn higher_priority_runs_first(pool: PgPool) {
    let probe = Probe::default();
    let low = enqueue(&pool, Noop { n: 1 }).await.unwrap().id();
    let high = Enqueue::new(Noop { n: 2 })
        .priority(5)
        .execute(&pool)
        .await
        .unwrap()
        .id();
    worker(&pool, &probe)
        .queue("default", 1)
        .drain()
        .await
        .unwrap();
    assert_eq!(probe.ids(), [high, low]);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_worker_runs_only_its_queues_and_kinds(pool: PgPool) {
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Other;
    impl Job for Other {
        const KIND: &'static str = "other";
        type State = Probe;
        async fn run(self, _cx: JobContext<Probe>) -> Result<(), JobError> {
            Ok(())
        }
    }

    let probe = Probe::default();
    let elsewhere = Enqueue::new(Noop { n: 1 })
        .queue("elsewhere")
        .execute(&pool)
        .await
        .unwrap()
        .id();
    let unknown = enqueue(&pool, Other).await.unwrap().id();
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 0);
    assert_eq!(job(&pool, elsewhere).await.state, State::Queued);
    assert_eq!(job(&pool, unknown).await.state, State::Queued);

    let ran = worker(&pool, &probe)
        .queue("elsewhere", 1)
        .drain()
        .await
        .unwrap();
    assert_eq!(ran, 1);
    assert_eq!(job(&pool, elsewhere).await.state, State::Done);
    assert_eq!(job(&pool, unknown).await.state, State::Queued);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_unique_key_holds_while_its_job_is_queued_or_running(pool: PgPool) {
    let probe = Probe::default();
    let keyed = || Enqueue::new(Noop { n: 1 }).unique_key("k");
    let first = keyed().execute(&pool).await.unwrap();
    assert!(!first.is_duplicate());
    let second = keyed().execute(&pool).await.unwrap();
    assert_eq!(second, Enqueued::Duplicate(first.id()));

    // While it runs, too.
    sqlx::query("UPDATE sokkel_jobs SET state = 'running' WHERE id = $1")
        .bind(first.id())
        .execute(&pool)
        .await
        .unwrap();
    assert!(keyed().execute(&pool).await.unwrap().is_duplicate());
    sqlx::query("UPDATE sokkel_jobs SET state = 'queued' WHERE id = $1")
        .bind(first.id())
        .execute(&pool)
        .await
        .unwrap();

    // Another kind may use the same key.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct Twin;
    impl Job for Twin {
        const KIND: &'static str = "twin";
        type State = Probe;
        async fn run(self, _cx: JobContext<Probe>) -> Result<(), JobError> {
            Ok(())
        }
    }
    let twin = Enqueue::new(Twin)
        .unique_key("k")
        .execute(&pool)
        .await
        .unwrap();
    assert!(!twin.is_duplicate());

    // Once done, the key is free again.
    worker(&pool, &probe).drain().await.unwrap();
    let third = keyed().execute(&pool).await.unwrap();
    assert!(!third.is_duplicate());
    assert_ne!(third.id(), first.id());
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn concurrent_enqueues_with_one_key_make_one_job(pool: PgPool) {
    let tasks: Vec<_> = (0..20)
        .map(|n| {
            let pool = pool.clone();
            tokio::spawn(async move {
                Enqueue::new(Noop { n })
                    .unique_key("once")
                    .execute(&pool)
                    .await
                    .unwrap()
            })
        })
        .collect();
    let mut ids = Vec::new();
    for task in tasks {
        ids.push(task.await.unwrap().id());
    }
    ids.dedup();
    assert_eq!(ids.len(), 1, "{ids:?}");
    assert_eq!(count(&pool, State::Queued).await, 1);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_job_for_later_waits_for_its_time(pool: PgPool) {
    let probe = Probe::default();
    let later = Enqueue::new(Noop { n: 1 })
        .delay(Duration::from_secs(3600))
        .execute(&pool)
        .await
        .unwrap()
        .id();
    let at = chrono::Utc::now() + chrono::Duration::hours(2);
    let much_later = Enqueue::new(Noop { n: 2 })
        .run_at(at)
        .execute(&pool)
        .await
        .unwrap()
        .id();
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 0);
    let stored = job(&pool, much_later).await;
    assert_eq!(stored.run_at.timestamp_micros(), at.timestamp_micros());

    make_due(&pool, later).await;
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 1);
    assert_eq!(probe.ids(), [later]);
    assert_eq!(job(&pool, much_later).await.state, State::Queued);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_job_enqueued_in_a_rolled_back_transaction_does_not_exist(pool: PgPool) {
    let probe = Probe::default();
    sqlx::query("CREATE TABLE orders (id bigint PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO orders VALUES (1)")
        .execute(&mut *tx)
        .await
        .unwrap();
    let id = enqueue(&mut *tx, Noop { n: 1 }).await.unwrap().id();
    // Not visible, nor runnable, before the commit.
    assert!(admin::get(&pool, id).await.unwrap().is_none());
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 0);
    tx.rollback().await.unwrap();

    assert!(admin::get(&pool, id).await.unwrap().is_none());
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 0);

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("INSERT INTO orders VALUES (2)")
        .execute(&mut *tx)
        .await
        .unwrap();
    let id = enqueue(&mut tx, Noop { n: 2 }).await.unwrap().id();
    tx.commit().await.unwrap();
    assert_eq!(worker(&pool, &probe).drain().await.unwrap(), 1);
    assert_eq!(probe.ids(), [id]);
}

#[sqlx::test(migrator = "sokkel_jobs::MIGRATOR")]
async fn a_handler_can_complete_its_job_in_its_own_transaction(pool: PgPool) {
    #[derive(serde::Serialize, serde::Deserialize)]
    enum Book {
        /// Commit, and succeed.
        Commit,
        /// Roll back, and give up.
        RollBackAndFail,
        /// Roll back, yet succeed.
        RollBackAndSucceed,
    }
    impl Job for Book {
        const KIND: &'static str = "book";
        type State = Probe;
        async fn run(self, cx: JobContext<Probe>) -> Result<(), JobError> {
            let mut tx = cx.pool().begin().await?;
            sqlx::query("INSERT INTO entries (job) VALUES ($1)")
                .bind(cx.id())
                .execute(&mut *tx)
                .await?;
            assert!(cx.complete(&mut tx).await.unwrap());
            match self {
                Book::Commit => {
                    tx.commit().await?;
                    Ok(())
                }
                Book::RollBackAndFail => {
                    tx.rollback().await?;
                    Err(JobError::give_up("rolled back"))
                }
                Book::RollBackAndSucceed => {
                    tx.rollback().await?;
                    Ok(())
                }
            }
        }
    }

    sqlx::query("CREATE TABLE entries (job uuid PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    let kept = enqueue(&pool, Book::Commit).await.unwrap().id();
    let undone = enqueue(&pool, Book::RollBackAndFail).await.unwrap().id();
    let done_anyway = enqueue(&pool, Book::RollBackAndSucceed).await.unwrap().id();
    Worker::new(pool.clone(), Probe::default())
        .register::<Book>()
        .drain()
        .await
        .unwrap();

    let entries: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT job FROM entries")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(entries, [kept]);
    assert_eq!(job(&pool, kept).await.state, State::Done);
    let undone = job(&pool, undone).await;
    assert_eq!(undone.state, State::Failed);
    assert_eq!(undone.last_error.as_deref(), Some("rolled back"));
    assert_eq!(job(&pool, done_anyway).await.state, State::Done);
}
