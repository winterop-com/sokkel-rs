//! Failing jobs: retried with backoff, retried after a wait the handler
//! names, given up on, then retried by hand.
//!
//! ```sh
//! DATABASE_URL=postgres://localhost/scratch cargo run --example retries
//! ```

use std::time::Duration;

use serde::{Deserialize, Serialize};
use sokkel_jobs::{Backoff, Event, Job, JobContext, JobError, State, Worker, admin};
use sqlx::PgPool;

/// Call a service that fails at first.
#[derive(Serialize, Deserialize)]
enum Call {
    /// Fails with an error until the given attempt.
    Unstable { succeeds_on: i32 },
    /// Rate limited once: asks to be retried after a second.
    RateLimited,
    /// The thing to call does not exist: retrying will not help.
    Missing,
}

impl Job for Call {
    const KIND: &'static str = "example_call";
    const MAX_ATTEMPTS: i32 = 4;
    // Short waits, so the example finishes quickly: 0.5-1 s, then 1-2 s.
    const BACKOFF: Backoff = Backoff::exponential(Duration::from_secs(1), Duration::from_secs(4));
    type State = ();

    async fn run(self, cx: JobContext<()>) -> Result<(), JobError> {
        match self {
            Call::Unstable { succeeds_on } if cx.attempt() < succeeds_on => {
                // Any error converts with `?` and is retried after the backoff.
                Err(std::io::Error::other("connection reset"))?
            }
            Call::Unstable { .. } => Ok(()),
            Call::RateLimited if cx.attempt() == 1 => Err(JobError::retry_after(
                Duration::from_secs(1),
                "429 Too Many Requests",
            )),
            Call::RateLimited => Ok(()),
            Call::Missing => Err(JobError::give_up("404 Not Found")),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let url = std::env::var("DATABASE_URL").map_err(|_| "set DATABASE_URL")?;
    let pool = PgPool::connect(&url).await?;
    sokkel_jobs::MIGRATOR.run(&pool).await?;

    let ids = [
        sokkel_jobs::enqueue(&pool, Call::Unstable { succeeds_on: 3 })
            .await?
            .id(),
        sokkel_jobs::enqueue(&pool, Call::RateLimited).await?.id(),
        sokkel_jobs::enqueue(&pool, Call::Missing).await?.id(),
    ];
    let missing = ids[2];

    let running = Worker::new(pool.clone(), ())
        .register::<Call>()
        .on_event(|event| match event {
            Event::Succeeded { job, .. } => {
                println!("attempt {} of {} succeeded", job.attempt, job.id)
            }
            Event::Retrying {
                job, error, delay, ..
            } => println!(
                "attempt {} of {} failed ({error}); next in {delay:.1?}",
                job.attempt, job.id
            ),
            Event::Failed { job, error, .. } => {
                println!(
                    "attempt {} of {} failed for good: {error}",
                    job.attempt, job.id
                );
            }
            _ => {}
        })
        .start()
        .await?;

    // Wait until all three have finished, one way or the other.
    'waiting: loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        for id in ids {
            let finished = admin::get(&pool, id)
                .await?
                .is_some_and(|job| job.state.is_finished());
            if !finished {
                continue 'waiting;
            }
        }
        break;
    }
    running.shutdown().await?;

    let failed = admin::get(&pool, missing).await?.ok_or("the job is gone")?;
    println!(
        "{} is {} after {} attempt(s): {:?}",
        failed.id, failed.state, failed.attempts, failed.last_error
    );
    // After fixing the cause, an operator queues it again.
    admin::retry(&pool, failed.id).await?;
    let state = admin::get(&pool, missing).await?.map(|j| j.state);
    assert_eq!(state, Some(State::Queued));
    println!("retried by hand: queued again");
    // Leave the example's job cancelled rather than for another worker.
    admin::cancel(&pool, missing).await?;
    Ok(())
}
