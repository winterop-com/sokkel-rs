//! Enqueueing: in the caller's transaction (the outbox), for later, with a
//! unique key, and with options; then a look at what is queued.
//!
//! ```sh
//! DATABASE_URL=postgres://localhost/scratch cargo run --example enqueue
//! ```

use std::time::Duration;

use serde::{Deserialize, Serialize};
use sokkel_jobs::{Enqueue, Job, JobContext, JobError, State, Worker, admin};
use sqlx::PgPool;

/// Email the confirmation of an order.
#[derive(Serialize, Deserialize)]
struct ConfirmOrder {
    order: i64,
}

impl Job for ConfirmOrder {
    const KIND: &'static str = "example_confirm_order";
    type State = ();

    async fn run(self, _cx: JobContext<()>) -> Result<(), JobError> {
        println!("  confirming order {}", self.order);
        Ok(())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let url = std::env::var("DATABASE_URL").map_err(|_| "set DATABASE_URL")?;
    let pool = PgPool::connect(&url).await?;
    sokkel_jobs::MIGRATOR.run(&pool).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS example_orders (id bigint PRIMARY KEY)")
        .execute(&pool)
        .await?;
    let next: i64 = sqlx::query_scalar("SELECT coalesce(max(id), 0) + 1 FROM example_orders")
        .fetch_one(&pool)
        .await?;

    // The outbox: the order and the job to confirm it commit together.
    // There is never an order without its confirmation, nor a
    // confirmation of an order that was never placed.
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO example_orders (id) VALUES ($1)")
        .bind(next)
        .execute(&mut *tx)
        .await?;
    let placed = sokkel_jobs::enqueue(&mut *tx, ConfirmOrder { order: next }).await?;
    tx.commit().await?;
    println!("order {next} placed, confirmation job {}", placed.id());

    // When the transaction rolls back, the job goes with it.
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO example_orders (id) VALUES ($1)")
        .bind(next + 1)
        .execute(&mut *tx)
        .await?;
    let abandoned = sokkel_jobs::enqueue(&mut *tx, ConfirmOrder { order: next + 1 }).await?;
    tx.rollback().await?;
    let gone = admin::get(&pool, abandoned.id()).await?.is_none();
    println!("order {} rolled back; its job is gone: {gone}", next + 1);

    // For later, de-duplicated: a reminder per order, however often it
    // is asked for while the first one waits.
    for _ in 0..3 {
        let reminder = Enqueue::new(ConfirmOrder { order: next })
            .delay(Duration::from_secs(3600))
            .unique_key(format!("reminder:{next}"))
            .priority(-1)
            .execute(&pool)
            .await?;
        println!("reminder {:?}", reminder);
    }

    println!("queued now:");
    for job in admin::list(
        &pool,
        &admin::Filter::new()
            .state(State::Queued)
            .kind(ConfirmOrder::KIND),
    )
    .await?
    {
        println!("  {} {} due {}", job.id, job.payload, job.run_at);
    }

    // Run what is due (the confirmation, not the reminder), then stop.
    let ran = Worker::new(pool.clone(), ())
        .register::<ConfirmOrder>()
        .drain()
        .await?;
    println!("ran {ran} job(s)");
    Ok(())
}
