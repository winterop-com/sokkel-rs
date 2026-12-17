//! The relay on Postgres: hubs of several processes (here, several hubs on
//! one database) that each deliver what any of them publishes, once.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{Duration, Instant};

use sokkel_live::postgres::{DEFAULT_CHANNEL, PgRelay};
use sokkel_live::{Delivery, Hub, Subscription, TryRecvError};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgListener, PgPoolOptions};

type Chat = Hub<String, String>;

/// A pool with its connections made already: a debug build takes a
/// while to make one, longer than the tests wait.
async fn pool(options: PgConnectOptions) -> PgPool {
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect_with(options)
        .await
        .unwrap();
    let made = futures_util::future::join_all((0..10).map(|_| pool.acquire())).await;
    assert!(made.iter().all(Result::is_ok));
    pool
}

async fn relayed(pool: &PgPool) -> Chat {
    Hub::relayed(64, PgRelay::connect(pool, DEFAULT_CHANNEL).await.unwrap())
}

fn lobby() -> String {
    "room:lobby".to_owned()
}

/// The next delivery, which must come within a few seconds.
async fn next(sub: &mut Subscription<String, String>) -> (u64, String) {
    let Delivery { seq, message, .. } = tokio::time::timeout(Duration::from_secs(5), sub.recv())
        .await
        .expect("nothing arrived")
        .unwrap();
    (seq, message)
}

/// Nothing more arrives for a while.
async fn quiet(sub: &mut Subscription<String, String>) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(sub.try_recv(), Err(TryRecvError::Empty));
}

async fn stored_rows(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sokkel_live_relay")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_publish_on_either_hub_reaches_both_once(_: PgPoolOptions, options: PgConnectOptions) {
    let pool = pool(options).await;
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    let mut on_east = east.subscribe([lobby()]);
    let mut on_west = west.subscribe([lobby()]);

    // The count is of the publishing hub's own subscribers.
    assert_eq!(east.publish(&lobby(), "from east".to_owned()), 1);
    assert_eq!(next(&mut on_east).await, (1, "from east".to_owned()));
    assert_eq!(next(&mut on_west).await, (1, "from east".to_owned()));

    assert_eq!(west.publish(&lobby(), "from west".to_owned()), 1);
    assert_eq!(next(&mut on_east).await, (2, "from west".to_owned()));
    assert_eq!(next(&mut on_west).await, (2, "from west".to_owned()));

    // Neither hub delivered its own message again when the relay echoed it.
    quiet(&mut on_east).await;
    quiet(&mut on_west).await;
    drop((on_east, on_west, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn the_same_message_twice_arrives_twice(_: PgPoolOptions, options: PgConnectOptions) {
    let pool = pool(options).await;
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    let mut on_west = west.subscribe([lobby()]);

    // Sent in one batch, these would be one notification to Postgres.
    for _ in 0..5 {
        east.publish(&lobby(), "again".to_owned());
    }
    for seq in 1..=5 {
        assert_eq!(next(&mut on_west).await, (seq, "again".to_owned()));
    }
    quiet(&mut on_west).await;
    drop((on_west, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_message_over_the_notify_limit_arrives_in_order(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    let mut on_west = west.subscribe([lobby()]);

    // 2 bytes a character: 24,000 bytes, three times what NOTIFY takes.
    let big = "\u{f8}".repeat(12_000);
    east.publish(&lobby(), "before".to_owned());
    east.publish(&lobby(), big.clone());
    east.publish(&lobby(), "after".to_owned());

    assert_eq!(next(&mut on_west).await, (1, "before".to_owned()));
    assert_eq!(next(&mut on_west).await, (2, big));
    assert_eq!(next(&mut on_west).await, (3, "after".to_owned()));
    quiet(&mut on_west).await;
    assert_eq!(stored_rows(&pool).await, 1);
    drop((on_west, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn stored_messages_are_deleted_after_keep(_: PgPoolOptions, options: PgConnectOptions) {
    let pool = pool(options).await;
    let relay = PgRelay::connect(&pool, DEFAULT_CHANNEL)
        .await
        .unwrap()
        .keep(Duration::from_millis(500));
    let east: Chat = Hub::relayed(64, relay);
    let west = relayed(&pool).await;
    let mut on_west = west.subscribe([lobby()]);

    east.publish(&lobby(), "x".repeat(10_000));
    assert_eq!(next(&mut on_west).await.1.len(), 10_000);
    let deadline = Instant::now() + Duration::from_secs(5);
    while stored_rows(&pool).await > 0 {
        assert!(
            Instant::now() < deadline,
            "the stored message was not deleted"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop((on_west, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_dropped_listen_connection_is_made_again(_: PgPoolOptions, options: PgConnectOptions) {
    let pool = pool(options).await;
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    let mut on_west = west.subscribe([lobby()]);
    east.publish(&lobby(), "before".to_owned());
    assert_eq!(next(&mut on_west).await, (1, "before".to_owned()));

    let ended: Vec<bool> = sqlx::query_scalar(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity
         WHERE datname = current_database() AND query LIKE 'LISTEN %'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(ended, [true, true]);

    // What is sent before the listener is back is lost; after, it arrives.
    let deadline = Instant::now() + Duration::from_secs(10);
    let arrived = loop {
        assert!(
            Instant::now() < deadline,
            "nothing arrived after the connection was lost"
        );
        east.publish(&lobby(), "after".to_owned());
        if let Ok(Ok(d)) = tokio::time::timeout(Duration::from_millis(200), on_west.recv()).await {
            break d;
        }
    };
    assert_eq!(arrived.message, "after");
    drop((on_west, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_hub_without_a_relay_behaves_as_before(_: PgPoolOptions, options: PgConnectOptions) {
    let pool = pool(options).await;
    let mut watch = PgListener::connect_with(&pool).await.unwrap();
    watch.listen(DEFAULT_CHANNEL).await.unwrap();
    let relayed = relayed(&pool).await;

    // Neither Serialize nor Deserialize: a hub alone needs neither.
    #[derive(Clone, Debug, PartialEq)]
    struct Local(u32);
    let alone = Hub::<String, Local>::new(8);
    let mut sub = alone.subscribe([lobby()]);
    let mut beside = relayed.subscribe([lobby()]);

    assert_eq!(alone.publish(&lobby(), Local(1)), 1);
    assert_eq!(alone.publish(&lobby(), Local(2)), 1);
    let got: Vec<_> = (0..2).map(|_| sub.try_recv().unwrap()).collect();
    assert_eq!(
        got.into_iter()
            .map(|d| (d.seq, d.message))
            .collect::<Vec<_>>(),
        [(1, Local(1)), (2, Local(2))]
    );

    // Nothing of it went to the database, nor to the relayed hub.
    let heard = tokio::time::timeout(Duration::from_millis(300), watch.recv()).await;
    assert!(heard.is_err(), "the hub without a relay notified");
    assert_eq!(beside.try_recv(), Err(TryRecvError::Empty));

    // And the relayed hub's own publish is heard on the channel.
    relayed.publish(&lobby(), "relayed".to_owned());
    let heard = tokio::time::timeout(Duration::from_secs(5), watch.recv()).await;
    assert!(heard.unwrap().unwrap().payload().contains("relayed"));
    drop((sub, beside, alone, relayed, watch));
    pool.close().await;
}

/// How many messages a second one relay carries to another process, and
/// how many separate notifying transactions the server commits. Run with
/// `cargo test -p sokkel-live --features postgres --test relay throughput
/// -- --ignored --nocapture`.
#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
#[ignore = "a measurement, not a test"]
async fn throughput(_: PgPoolOptions, options: PgConnectOptions) {
    let pool = pool(options).await;
    // Buffers that hold the window, so no message is dropped as missed.
    let east: Chat = Hub::relayed(
        4_096,
        PgRelay::connect(&pool, DEFAULT_CHANNEL).await.unwrap(),
    );
    let west: Chat = Hub::relayed(
        4_096,
        PgRelay::connect(&pool, DEFAULT_CHANNEL).await.unwrap(),
    );
    let mut on_west = west.subscribe([lobby()]);
    let total = 50_000_u64;
    let window = 2_000;
    let started = Instant::now();
    let (mut sent, mut received) = (0, 0);
    while received < total {
        while sent < total && sent - received < window {
            east.publish(&lobby(), format!("message {sent}"));
            sent += 1;
        }
        next(&mut on_west).await;
        received += 1;
    }
    let elapsed = started.elapsed().as_secs_f64();
    println!(
        "relay: {total} messages in {elapsed:.2} s, {:.0} a second",
        total as f64 / elapsed
    );

    for synchronous in ["on", "off"] {
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let pool = pool.clone();
                tokio::spawn(async move {
                    let mut conn = pool.acquire().await.unwrap();
                    sqlx::query(sqlx::AssertSqlSafe(format!(
                        "SET synchronous_commit = {synchronous}"
                    )))
                    .execute(&mut *conn)
                    .await
                    .unwrap();
                    let until = Instant::now() + Duration::from_secs(3);
                    let mut n = 0_u64;
                    while Instant::now() < until {
                        sqlx::query("SELECT pg_notify('elsewhere', $1)")
                            .bind(n.to_string())
                            .execute(&mut *conn)
                            .await
                            .unwrap();
                        n += 1;
                    }
                    n
                })
            })
            .collect();
        let mut commits = 0;
        for task in tasks {
            commits += task.await.unwrap();
        }
        println!(
            "one notification a transaction, 8 connections, synchronous_commit {synchronous}: {:.0} commits a second",
            commits as f64 / 3.0
        );
    }
    drop((on_west, east, west));
    pool.close().await;
}
