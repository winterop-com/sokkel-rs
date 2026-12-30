//! The relay on Postgres: hubs of several processes (here, several hubs on
//! one database) that each deliver what any of them publishes, once.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{Duration, Instant};

use sokkel_live::postgres::{DEFAULT_CHANNEL, PgRelay};
use sokkel_live::{Delivery, Hub, RecvError, Subscription, TryRecvError};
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
async fn a_dropped_listen_connection_is_made_again_and_its_subscribers_told(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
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

    // Once the listener is back, what was sent meanwhile is counted as
    // missed, and what is sent after it arrives.
    let told = tokio::time::timeout(Duration::from_secs(10), on_west.recv())
        .await
        .expect("the subscriber was not told of the gap");
    assert_eq!(told, Err(RecvError::Missed(1)));
    east.publish(&lobby(), "after".to_owned());
    assert_eq!(next(&mut on_west).await, (2, "after".to_owned()));
    drop((on_west, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn messages_a_relay_could_not_queue_are_told_to_the_others_by_topic(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let mut watch = PgListener::connect_with(&pool).await.unwrap();
    watch.listen(DEFAULT_CHANNEL).await.unwrap();
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    let mut on_west = west.subscribe([lobby()]);
    // Watched on west, so east sends it, and not read.
    let _flood_on_west = west.subscribe(["room:flood".to_owned()]);
    east.publish(&lobby(), "before".to_owned());
    assert_eq!(next(&mut on_west).await, (1, "before".to_owned()));

    // Far more than the relay's queue holds, at once: what does not fit is
    // lost to the other process, and the notice names the room.
    for n in 0..50_000 {
        east.publish(&"room:flood".to_owned(), n.to_string());
    }
    let notice = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let n = watch.recv().await.unwrap();
            if n.payload().starts_with('!') {
                return n.payload().to_owned();
            }
        }
    })
    .await
    .expect("no notice of the loss");
    assert!(notice.ends_with(r#":["room:flood"]"#), "{notice}");

    // The lobby lost nothing, so its subscriber is not told.
    quiet(&mut on_west).await;
    east.publish(&lobby(), "after".to_owned());
    assert_eq!(next(&mut on_west).await, (2, "after".to_owned()));
    drop((on_west, east, west, watch));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_notice_of_lost_messages_on_topics_is_missed_by_their_subscribers_only(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let hub = relayed(&pool).await;
    let mut lobby_sub = hub.subscribe([lobby()]);
    let mut other_sub = hub.subscribe(["room:other".to_owned()]);
    let mut both = hub.subscribe([lobby(), "room:other".to_owned()]);

    sqlx::query("SELECT pg_notify($1, '!1:[\"room:lobby\",\"room:none\"]')")
        .bind(DEFAULT_CHANNEL)
        .execute(&pool)
        .await
        .unwrap();
    for sub in [&mut lobby_sub, &mut both] {
        let told = tokio::time::timeout(Duration::from_secs(5), sub.recv())
            .await
            .expect("the subscriber was not told of the loss");
        assert_eq!(told, Err(RecvError::Missed(1)), "told once");
    }
    quiet(&mut other_sub).await;
    quiet(&mut both).await;
    drop((lobby_sub, other_sub, both, hub));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_notice_of_lost_messages_on_every_topic_is_missed_by_every_subscriber(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let hub = relayed(&pool).await;
    let mut lobby_sub = hub.subscribe([lobby()]);
    let mut other_sub = hub.subscribe(["room:other".to_owned()]);

    // As another process's relay notifies it (the relay listens once connected).
    sqlx::query("SELECT pg_notify($1, '!1')")
        .bind(DEFAULT_CHANNEL)
        .execute(&pool)
        .await
        .unwrap();
    for sub in [&mut lobby_sub, &mut other_sub] {
        let told = tokio::time::timeout(Duration::from_secs(5), sub.recv())
            .await
            .expect("the subscriber was not told of the loss");
        assert_eq!(told, Err(RecvError::Missed(1)));
    }
    quiet(&mut lobby_sub).await;
    drop((lobby_sub, other_sub, hub));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_stored_message_that_cannot_be_read_is_missed(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let hub = relayed(&pool).await;
    let mut sub = hub.subscribe([lobby()]);

    // As another process's relay notifies a stored message. First the row
    // is deleted already, then the read fails.
    for prepare in [
        "SELECT 1",
        "ALTER TABLE sokkel_live_relay RENAME TO elsewhere",
    ] {
        sqlx::query(prepare).execute(&pool).await.unwrap();
        sqlx::query("SELECT pg_notify($1, '@1:999')")
            .bind(DEFAULT_CHANNEL)
            .execute(&pool)
            .await
            .unwrap();
        let told = tokio::time::timeout(Duration::from_secs(5), sub.recv())
            .await
            .unwrap_or_else(|_| panic!("the subscriber was not told of the loss: {prepare}"));
        assert_eq!(told, Err(RecvError::Missed(1)), "{prepare}");
    }
    drop((sub, hub));
    pool.close().await;
}

/// The next frame notified on the channel within `within`, skipping what
/// the relays tell each other.
async fn next_frame(watch: &mut PgListener, within: Duration) -> Option<String> {
    tokio::time::timeout(within, async {
        loop {
            let n = watch.recv().await.unwrap();
            if n.payload().starts_with(['=', '@']) {
                return n.payload().to_owned();
            }
        }
    })
    .await
    .ok()
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_hub_without_a_relay_behaves_as_before(_: PgPoolOptions, options: PgConnectOptions) {
    let pool = pool(options).await;
    let mut watch = PgListener::connect_with(&pool).await.unwrap();
    watch.listen(DEFAULT_CHANNEL).await.unwrap();
    let relayed_hub = relayed(&pool).await;
    let elsewhere = relayed(&pool).await;
    let mut on_elsewhere = elsewhere.subscribe([lobby()]);

    // Neither Serialize nor Deserialize: a hub alone needs neither.
    #[derive(Clone, Debug, PartialEq)]
    struct Local(u32);
    let alone = Hub::<String, Local>::new(8);
    let mut sub = alone.subscribe([lobby()]);
    let mut beside = relayed_hub.subscribe([lobby()]);

    assert_eq!(alone.publish(&lobby(), Local(1)), 1);
    assert_eq!(alone.publish(&lobby(), Local(2)), 1);
    let got: Vec<_> = (0..2).map(|_| sub.try_recv().unwrap()).collect();
    assert_eq!(
        got.into_iter()
            .map(|d| (d.seq, d.message))
            .collect::<Vec<_>>(),
        [(1, Local(1)), (2, Local(2))]
    );

    // Nothing of it went to the database, nor to the relayed hubs.
    let heard = next_frame(&mut watch, Duration::from_millis(300)).await;
    assert!(
        heard.is_none(),
        "the hub without a relay notified: {heard:?}"
    );
    assert_eq!(beside.try_recv(), Err(TryRecvError::Empty));

    // And the relayed hub's own publish, watched elsewhere, is heard on the
    // channel.
    relayed_hub.publish(&lobby(), "relayed".to_owned());
    let heard = next_frame(&mut watch, Duration::from_secs(5)).await;
    assert!(heard.unwrap().contains("relayed"));
    assert_eq!(next(&mut on_elsewhere).await, (1, "relayed".to_owned()));
    drop((
        sub,
        beside,
        on_elsewhere,
        alone,
        relayed_hub,
        elsewhere,
        watch,
    ));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_relay_sends_only_what_another_process_watches(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let mut watch = PgListener::connect_with(&pool).await.unwrap();
    watch.listen(DEFAULT_CHANNEL).await.unwrap();
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    let mut on_east = east.subscribe([lobby()]);

    // Watched on east only: east's own subscribers get it, the channel not.
    east.publish(&lobby(), "mine".to_owned());
    assert_eq!(next(&mut on_east).await, (1, "mine".to_owned()));
    let heard = next_frame(&mut watch, Duration::from_millis(500)).await;
    assert!(
        heard.is_none(),
        "sent though nobody else watches: {heard:?}"
    );

    // Once west watches the room, east sends it; what east held for want of
    // a watcher is two seconds old by then, so dropped.
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let mut on_west = west.subscribe([lobby()]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    east.publish(&lobby(), "ours".to_owned());
    assert_eq!(next(&mut on_west).await, (1, "ours".to_owned()));
    assert!(
        next_frame(&mut watch, Duration::from_secs(5))
            .await
            .is_some()
    );

    // And when west no longer does, no longer.
    drop(on_west);
    tokio::time::sleep(Duration::from_millis(300)).await;
    while next_frame(&mut watch, Duration::from_millis(100))
        .await
        .is_some()
    {}
    east.publish(&lobby(), "mine again".to_owned());
    let heard = next_frame(&mut watch, Duration::from_millis(500)).await;
    assert!(
        heard.is_none(),
        "sent after the other stopped watching: {heard:?}"
    );
    drop((on_east, east, west, watch));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_message_sent_as_another_process_starts_to_watch_reaches_it(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    // Subscribed on west and published on east at once: east has not yet
    // heard west watches, so it holds the message, and sends it when it
    // hears.
    let mut on_west = west.subscribe([lobby()]);
    east.publish(&lobby(), "at once".to_owned());
    assert_eq!(next(&mut on_west).await, (1, "at once".to_owned()));
    quiet(&mut on_west).await;
    drop((on_west, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_relay_reads_what_the_others_watch_when_it_starts(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let west = relayed(&pool).await;
    let mut on_west = west.subscribe([lobby()]);
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Started after west announced: it reads the table.
    let east = relayed(&pool).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    east.publish(&lobby(), "late".to_owned());
    assert_eq!(next(&mut on_west).await, (1, "late".to_owned()));
    drop((on_west, east, west));
    pool.close().await;
}

async fn interest_rows(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sokkel_live_interest")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Waits until the interest table has `rows` rows.
async fn announced(pool: &PgPool, rows: i64) {
    let waited = Instant::now();
    while interest_rows(pool).await != rows {
        assert!(
            waited.elapsed() < Duration::from_secs(10),
            "never announced"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Text of `bytes` bytes that Postgres cannot compress.
fn random_text(bytes: usize) -> String {
    let mut seed: u64 = 7;
    let mut text = String::with_capacity(bytes + 16);
    while text.len() < bytes {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        text.push_str(&format!("{:016x}", seed ^ (seed >> 29)));
    }
    text.truncate(bytes);
    text
}

/// Makes the database refuse the interest in `topic` (as JSON) with the
/// SQLSTATE `code`, for as long as the table `refused` has its row. The
/// sequence `refusals` counts the refusals.
async fn refuse(pool: &PgPool, topic: &str, code: &str) {
    for statement in [
        "CREATE TABLE refused (topic text PRIMARY KEY, code text NOT NULL)",
        "CREATE SEQUENCE refusals",
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql AS $$
        DECLARE refusal text;
        BEGIN
            SELECT r.code INTO refusal FROM refused r WHERE r.topic = NEW.topic;
            IF refusal IS NOT NULL THEN
                PERFORM nextval('refusals');
                RAISE EXCEPTION 'refused for a test' USING ERRCODE = refusal;
            END IF;
            RETURN NEW;
        END $$",
        "CREATE TRIGGER refuse BEFORE INSERT ON sokkel_live_interest
        FOR EACH ROW EXECUTE FUNCTION refuse()",
    ] {
        sqlx::query(statement).execute(pool).await.unwrap();
    }
    sqlx::query("INSERT INTO refused (topic, code) VALUES ($1, $2)")
        .bind(topic)
        .bind(code)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_topic_over_the_limit_does_not_hold_the_topics_after_it(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    let mut on_east = east.subscribe([lobby()]);

    // The first topic is too long for the key of the interest table.
    on_east.join(random_text(3000));
    on_east.join("room:after".to_owned());
    announced(&pool, 2).await;
    west.publish(&"room:after".to_owned(), "hello".to_owned());
    assert_eq!(next(&mut on_east).await, (1, "hello".to_owned()));

    // A topic at the limit fits: 1998 bytes, and the two quotes of its JSON.
    let longest = random_text(1998);
    on_east.join(longest.clone());
    announced(&pool, 3).await;
    west.publish(&longest, "long".to_owned());
    assert_eq!(next(&mut on_east).await, (1, "long".to_owned()));
    drop((on_east, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn an_announcement_that_can_never_succeed_is_given_up(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    // 54000: a limit of the database, the same answer each time.
    refuse(&pool, "\"room:refused\"", "54000").await;
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    let mut on_east = east.subscribe([lobby()]);

    on_east.join("room:refused".to_owned());
    on_east.join("room:after".to_owned());
    announced(&pool, 2).await;
    west.publish(&"room:after".to_owned(), "hello".to_owned());
    assert_eq!(next(&mut on_east).await, (1, "hello".to_owned()));
    drop((on_east, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn an_announcement_that_fails_for_a_time_is_made_later(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    // 57P03: the server cannot take the statement now. This fault goes away.
    refuse(&pool, "\"room:later\"", "57P03").await;
    let (east, west) = (relayed(&pool).await, relayed(&pool).await);
    let mut on_east = east.subscribe([lobby()]);

    on_east.join("room:later".to_owned());
    let waited = Instant::now();
    while !sqlx::query_scalar::<_, bool>("SELECT is_called FROM refusals")
        .fetch_one(&pool)
        .await
        .unwrap()
    {
        assert!(waited.elapsed() < Duration::from_secs(10), "never tried");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(interest_rows(&pool).await, 1);

    // The fault is over. The relay tries again at its next change, in order.
    sqlx::query("DELETE FROM refused")
        .execute(&pool)
        .await
        .unwrap();
    on_east.join("room:after".to_owned());
    announced(&pool, 3).await;
    west.publish(&"room:later".to_owned(), "hello".to_owned());
    assert_eq!(next(&mut on_east).await, (1, "hello".to_owned()));
    drop((on_east, east, west));
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_relay_that_stops_takes_its_interest_with_it(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = pool(options).await;
    let west = relayed(&pool).await;
    let on_west = west.subscribe([lobby(), "room:other".to_owned()]);
    let waited = Instant::now();
    while interest_rows(&pool).await < 2 {
        assert!(waited.elapsed() < Duration::from_secs(5), "never announced");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop((on_west, west));
    let waited = Instant::now();
    while interest_rows(&pool).await > 0 {
        assert!(waited.elapsed() < Duration::from_secs(5), "never withdrawn");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    pool.close().await;
}

#[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
async fn a_relay_not_heard_from_is_forgotten(_: PgPoolOptions, options: PgConnectOptions) {
    let pool = pool(options).await;
    // A relay that died without a word: its interest is left behind, and
    // it was last seen long ago.
    for statement in [
        "INSERT INTO sokkel_live_relays (channel, relay, seen_at) VALUES ($1, '7', now() - interval '1 hour')",
        "INSERT INTO sokkel_live_interest (channel, relay, topic) VALUES ($1, '7', '\"room:lobby\"')",
    ] {
        sqlx::query(statement)
            .bind(DEFAULT_CHANNEL)
            .execute(&pool)
            .await
            .unwrap();
    }
    let living = Hub::<String, String>::relayed(
        64,
        PgRelay::connect(&pool, DEFAULT_CHANNEL)
            .await
            .unwrap()
            .keep(Duration::from_millis(200)),
    );
    let waited = Instant::now();
    while interest_rows(&pool).await > 0 {
        assert!(
            waited.elapsed() < Duration::from_secs(5),
            "the dead relay was not forgotten"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(living);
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
