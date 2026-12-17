//! Two servers' hubs joined through Postgres: what is published on either
//! reaches the subscribers of both, each once.
//!
//! ```text
//! make db   # Postgres on 127.0.0.1:54331, or set DATABASE_URL
//! cargo run -p sokkel-live --features postgres --example relay           # watch it
//! cargo run -p sokkel-live --features postgres --example relay -- check  # run it and check what each saw
//! ```
//!
//! Both "servers" run in this process, each with a pool of its own, as two
//! processes would. The relay's table is made in the database
//! `DATABASE_URL` names.

use std::time::Duration;

use sokkel_live::postgres::{MIGRATOR, PgRelay};
use sokkel_live::{Hub, Subscription};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

type Board = Hub<String, String>;

const URL: &str = "postgres://sokkel:sokkel@127.0.0.1:54331/sokkel";
const CHANNEL: &str = "sokkel_live_example";
const TOPIC: &str = "board";

/// One server: its own connections, and its hub on the relay.
async fn server(url: &str) -> Result<(PgPool, Board), sqlx::Error> {
    let pool = PgPoolOptions::new().max_connections(4).connect(url).await?;
    let relay = PgRelay::connect(&pool, CHANNEL).await?;
    Ok((pool, Hub::relayed(64, relay)))
}

/// What one server's subscriber received, in order.
async fn read(
    name: &str,
    sub: &mut Subscription<String, String>,
    n: usize,
    quiet: bool,
) -> Vec<String> {
    let mut seen = Vec::new();
    while seen.len() < n {
        match tokio::time::timeout(Duration::from_secs(5), sub.recv()).await {
            Ok(Ok(d)) => {
                if !quiet {
                    let short: String = d.message.chars().take(60).collect();
                    println!("{name:>5} #{}: {short}", d.seq);
                }
                seen.push(d.message);
            }
            Ok(Err(e)) => {
                eprintln!("{name}: {e}");
                break;
            }
            Err(_) => {
                eprintln!("{name}: nothing more arrived");
                break;
            }
        }
    }
    seen
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let check = std::env::args().nth(1).as_deref() == Some("check");
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| URL.to_owned());

    // Once, at start: the relay's table, beside the application's own.
    let setup = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await?;
    MIGRATOR.run(&setup).await?;
    setup.close().await;

    let (east_pool, east) = server(&url).await?;
    let (west_pool, west) = server(&url).await?;
    let mut on_east = east.subscribe([TOPIC.to_owned()]);
    let mut on_west = west.subscribe([TOPIC.to_owned()]);

    // Each server publishes in turn; the big one goes through the table.
    let notes = [
        ("east", "the kettle is on".to_owned()),
        ("west", "two sugars, please".to_owned()),
        ("east", format!("the recipe: {}", "stir. ".repeat(2_000))),
        ("west", "thanks".to_owned()),
    ];
    for (by, note) in &notes {
        let hub = if *by == "east" { &east } else { &west };
        hub.publish(&TOPIC.to_owned(), format!("{by}: {note}"));
        // In turn: each waits for the last to go round.
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let east_saw = read("east", &mut on_east, notes.len(), check).await;
    let west_saw = read("west", &mut on_west, notes.len(), check).await;
    drop((on_east, on_west, east, west));
    east_pool.close().await;
    west_pool.close().await;

    if check {
        let sent: Vec<String> = notes.iter().map(|(by, n)| format!("{by}: {n}")).collect();
        if east_saw != sent || west_saw != sent {
            eprintln!("relay: a server did not see every note once, in order");
            std::process::exit(1);
        }
        println!("relay: ok");
    }
    Ok(())
}
