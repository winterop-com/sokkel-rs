//! A fresh database for the documentation's examples. Not part of the
//! API.

use std::error::Error as StdError;
use std::future::Future;
use std::time::{SystemTime, UNIX_EPOCH};

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{AssertSqlSafe, PgPool};

/// The error type of the examples.
pub type BoxError = Box<dyn StdError + Send + Sync>;

/// Run `example` on a new, empty database, made from `DATABASE_URL`, then
/// drop it. Without `DATABASE_URL`, skip the example.
pub async fn with_database<F, Fut>(example: F) -> Result<(), BoxError>
where
    F: FnOnce(PgPool) -> Fut,
    Fut: Future<Output = Result<(), BoxError>>,
{
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL is not set: skipping the example");
        return Ok(());
    };
    let server = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let name = format!("sokkel_live_doc_{}_{now}", std::process::id());
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&server)
        .await?;
    let options = url.parse::<PgConnectOptions>()?.database(&name);
    let result = async {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect_with(options)
            .await?;
        let result = example(pool.clone()).await;
        pool.close().await;
        result
    }
    .await;
    sqlx::query(AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
    )))
    .execute(&server)
    .await?;
    result
}
