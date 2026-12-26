//! A worker process: two kinds of job, shared state, two queues, and a
//! graceful shutdown on Ctrl-C or SIGTERM.
//!
//! ```sh
//! DATABASE_URL=postgres://localhost/scratch cargo run --example worker
//! ```
//!
//! It creates the job tables if they are missing, enqueues a few jobs so
//! there is something to see, and runs until Ctrl-C. Run it in two
//! terminals at once: each job runs in exactly one of them.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sokkel_jobs::{Event, Job, JobContext, JobError, Worker};
use sqlx::PgPool;

/// What every handler is given: here a counter; in a real program the
/// clients and settings the jobs need.
#[derive(Clone, Default)]
struct App {
    thumbnails: Arc<AtomicU64>,
}

/// Make a thumbnail of an uploaded image.
#[derive(Serialize, Deserialize)]
struct Thumbnail {
    image: u64,
    width: u32,
}

impl Job for Thumbnail {
    const KIND: &'static str = "example_thumbnail";
    const QUEUE: &'static str = "media";
    type State = App;

    async fn run(self, cx: JobContext<App>) -> Result<(), JobError> {
        // Pretend to work, checking whether the worker is shutting down.
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(400)) => {}
            () = cx.stopping() => return Err(JobError::retry("stopped by shutdown")),
        }
        let made = cx.state().thumbnails.fetch_add(1, Ordering::SeqCst) + 1;
        println!(
            "  thumbnail of image {} at {} px ({made} made by this process)",
            self.image, self.width
        );
        Ok(())
    }
}

/// Send a notification.
#[derive(Serialize, Deserialize)]
struct Notify {
    to: String,
    text: String,
}

impl Job for Notify {
    const KIND: &'static str = "example_notify";
    type State = App;

    async fn run(self, _cx: JobContext<App>) -> Result<(), JobError> {
        println!("  to {}: {}", self.to, self.text);
        Ok(())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let url = std::env::var("DATABASE_URL").map_err(|_| "set DATABASE_URL")?;
    let pool = PgPool::connect(&url).await?;
    sokkel_jobs::MIGRATOR.run(&pool).await?;

    // Some work to do. In a real program this happens elsewhere, usually
    // inside the transaction that made the work necessary.
    for image in 1..=6 {
        sokkel_jobs::enqueue(&pool, Thumbnail { image, width: 320 }).await?;
    }
    sokkel_jobs::enqueue(
        &pool,
        Notify {
            to: "ana".into(),
            text: "your images are being processed".into(),
        },
    )
    .await?;

    println!("working; Ctrl-C to stop");
    Worker::new(pool, App::default())
        .register::<Thumbnail>()
        .register::<Notify>()
        // Thumbnails are heavy: two at a time. Notifications: the default.
        .queue("media", 2)
        .shutdown_timeout(Duration::from_secs(10))
        .on_event(|event| match event {
            Event::Started { job } => println!("{} {} started", job.kind, job.id),
            Event::Succeeded { job, elapsed } => {
                println!("{} {} done in {elapsed:?}", job.kind, job.id);
            }
            Event::Released { job } => println!("{} {} put back", job.kind, job.id),
            _ => {}
        })
        .run(async {
            shutdown_signal().await;
            println!("shutting down: finishing what runs");
        })
        .await?;
    Ok(())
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
