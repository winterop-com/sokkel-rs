//! Jobs and helpers the tests share.

#![allow(dead_code)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sokkel_jobs::{Backoff, Job, JobContext, JobError, JobRecord, State, admin};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

/// What the jobs report back to the test.
#[derive(Clone, Default)]
pub struct Probe {
    /// Each run's job id and attempt, in order.
    pub runs: Arc<Mutex<Vec<(Uuid, i32)>>>,
    /// How many handlers saw `is_stopping`.
    pub stopped: Arc<AtomicU32>,
}

impl Probe {
    pub fn record(&self, cx: &JobContext<Probe>) {
        self.runs.lock().unwrap().push((cx.id(), cx.attempt()));
    }

    pub fn count(&self) -> usize {
        self.runs.lock().unwrap().len()
    }

    pub fn ids(&self) -> Vec<Uuid> {
        self.runs
            .lock()
            .unwrap()
            .iter()
            .map(|(id, _)| *id)
            .collect()
    }

    /// Wait until at least `n` runs are recorded, for at most ten seconds.
    pub async fn wait_for(&self, n: usize) {
        for _ in 0..1000 {
            if self.count() >= n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("only {} of {n} runs after ten seconds", self.count());
    }
}

/// Succeeds at once.
#[derive(Debug, Serialize, Deserialize)]
pub struct Noop {
    pub n: u32,
}

impl Job for Noop {
    const KIND: &'static str = "noop";
    type State = Probe;

    async fn run(self, cx: JobContext<Probe>) -> Result<(), JobError> {
        cx.state().record(&cx);
        Ok(())
    }
}

/// Fails as it is told.
#[derive(Debug, Serialize, Deserialize)]
pub enum Flaky {
    /// Fails until this attempt, then succeeds.
    UntilAttempt(i32),
    /// Asks to be retried after this many seconds.
    RetryAfter(u64),
    /// Gives up.
    GiveUp,
    /// Gives up, with a NUL in the message.
    GiveUpWithNul,
    /// Panics.
    Panic,
}

impl Job for Flaky {
    const KIND: &'static str = "flaky";
    const MAX_ATTEMPTS: i32 = 3;
    const BACKOFF: Backoff = Backoff::exponential(Duration::from_secs(10), Duration::from_secs(60));
    type State = Probe;

    async fn run(self, cx: JobContext<Probe>) -> Result<(), JobError> {
        cx.state().record(&cx);
        match self {
            Flaky::UntilAttempt(n) if cx.attempt() >= n => Ok(()),
            Flaky::UntilAttempt(_) => Err(std::io::Error::other("not yet").into()),
            Flaky::RetryAfter(secs) => Err(JobError::retry_after(
                Duration::from_secs(secs),
                "rate limited",
            )),
            Flaky::GiveUp => Err(JobError::give_up("no such thing")),
            Flaky::GiveUpWithNul => Err(JobError::give_up("no\0such")),
            Flaky::Panic => panic!("the handler broke"),
        }
    }
}

/// Sleeps, then succeeds; stops early when asked if `cooperative`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Sleep {
    pub millis: u64,
    pub cooperative: bool,
}

impl Job for Sleep {
    const KIND: &'static str = "sleep";
    type State = Probe;

    async fn run(self, cx: JobContext<Probe>) -> Result<(), JobError> {
        let sleep = tokio::time::sleep(Duration::from_millis(self.millis));
        if self.cooperative {
            tokio::select! {
                () = sleep => {}
                () = cx.stopping() => {
                    cx.state().stopped.fetch_add(1, Ordering::SeqCst);
                    return Err(JobError::retry("asked to stop"));
                }
            }
        } else {
            sleep.await;
        }
        cx.state().record(&cx);
        Ok(())
    }
}

/// A pool of its own on the test's database, larger than the test pool,
/// for several workers at once.
pub async fn big_pool(options: PgConnectOptions) -> PgPool {
    PgPoolOptions::new()
        .max_connections(12)
        .connect_with(options)
        .await
        .unwrap()
}

pub async fn job(pool: &PgPool, id: Uuid) -> JobRecord {
    admin::get(pool, id).await.unwrap().unwrap()
}

pub async fn count(pool: &PgPool, state: State) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sokkel_jobs WHERE state = $1")
        .bind(state.as_str())
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Make a queued job due now, as if its wait had passed.
pub async fn make_due(pool: &PgPool, id: Uuid) {
    sqlx::query("UPDATE sokkel_jobs SET run_at = now() WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}
