//! Recurring jobs: one every two seconds and one from a cron expression,
//! enqueued once per run however many workers run them.
//!
//! ```sh
//! DATABASE_URL=postgres://localhost/scratch cargo run --example schedule
//! ```
//!
//! Run it in two terminals at once: the ticks are shared between them,
//! never doubled.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use sokkel_jobs::{Job, JobContext, JobError, Schedule, State, Worker, admin};
use sqlx::PgPool;

/// A heartbeat.
#[derive(Serialize, Deserialize)]
struct Tick {
    label: String,
}

impl Job for Tick {
    const KIND: &'static str = "example_tick";
    type State = ();

    async fn run(self, cx: JobContext<()>) -> Result<(), JobError> {
        println!(
            "  {} at {} (on {})",
            self.label,
            chrono::Utc::now().format("%H:%M:%S%.3f"),
            cx.worker()
        );
        Ok(())
    }
}

/// Housekeeping: forget finished jobs older than a week.
#[derive(Serialize, Deserialize)]
struct Purge;

impl Job for Purge {
    const KIND: &'static str = "example_purge";
    type State = ();

    async fn run(self, cx: JobContext<()>) -> Result<(), JobError> {
        let week = Duration::from_secs(7 * 24 * 3600);
        let done = admin::purge(cx.pool(), State::Done, week).await?;
        println!("  purged {done} done job(s)");
        Ok(())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let url = std::env::var("DATABASE_URL").map_err(|_| "set DATABASE_URL")?;
    let pool = PgPool::connect(&url).await?;
    sokkel_jobs::MIGRATOR.run(&pool).await?;

    let running = Worker::new(pool.clone(), ())
        .register::<Tick>()
        .register::<Purge>()
        .schedule(
            "example-tick",
            Schedule::every(Duration::from_secs(2)),
            Tick {
                label: "tick".into(),
            },
        )
        // Every night at 03:15 UTC.
        .schedule("example-purge", Schedule::cron("15 3 * * *")?, Purge)
        .poll_interval(Duration::from_secs(1))
        .start()
        .await?;

    for schedule in admin::schedules(&pool).await? {
        println!(
            "{} ({}) next at {}",
            schedule.name, schedule.spec, schedule.next_run_at
        );
    }
    println!("running for seven seconds");
    tokio::time::sleep(Duration::from_secs(7)).await;
    running.shutdown().await?;

    // Schedules outlive the process; remove the examples' so no other
    // worker on this database keeps running them.
    admin::unschedule(&pool, "example-tick").await?;
    admin::unschedule(&pool, "example-purge").await?;
    Ok(())
}
