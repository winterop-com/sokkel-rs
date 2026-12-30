//! A relay between the hubs of several processes on one Postgres database:
//! [`PgRelay`], on `LISTEN`/`NOTIFY`.
//!
//! Each process connects a relay to the database that the servers share,
//! on a channel that they agree on. It makes its hub with the relay
//! ([`Hub::relayed`](crate::Hub::relayed)). What is published on any of
//! the hubs then reaches the subscribers on all of them, each once.
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
//! # sokkel_live::doc_support::with_database(|pool| async move {
//! use sokkel_live::Hub;
//! use sokkel_live::postgres::{DEFAULT_CHANNEL, MIGRATOR, PgRelay};
//!
//! // Once, at start, beside the application's own migrations.
//! MIGRATOR.run(&pool).await?;
//!
//! // On each server, a hub joined to the others through the database.
//! let east: Hub<String, String> = Hub::relayed(64, PgRelay::connect(&pool, DEFAULT_CHANNEL).await?);
//! let west: Hub<String, String> = Hub::relayed(64, PgRelay::connect(&pool, DEFAULT_CHANNEL).await?);
//! let mut on_east = east.subscribe(["room:lobby".to_owned()]);
//! let mut on_west = west.subscribe(["room:lobby".to_owned()]);
//!
//! east.publish(&"room:lobby".to_owned(), "the kettle is on".to_owned());
//! assert_eq!(on_east.recv().await?.message, "the kettle is on");
//! assert_eq!(on_west.recv().await?.message, "the kettle is on");
//! # Ok(()) }).await }
//! ```
//!
//! # How it works
//!
//! [`Hub::publish`](crate::Hub::publish) queues the frame of each message
//! for the relay and returns. It never waits for the database.
//!
//! One task sends what is queued with `pg_notify` on the channel. It sends
//! all the queued frames (up to 256) in one statement, so in one
//! transaction. `synchronous_commit` is off for the transaction, because a
//! relayed message is not worth a wait for the disk.
//!
//! Another task holds a connection that `LISTEN`s on the channel. It gives
//! each notification to the hub. The hub publishes what came from the
//! other processes and ignores its own.
//!
//! The relay keeps one connection of the pool, to listen. It takes others
//! for a short time to send, to read a stored message and to delete old
//! ones. Make the pool large enough for them.
//!
//! The queue holds 4096 frames. If the database falls that far behind,
//! more messages are not relayed. The relay logs how many it lost and
//! tells the other processes (see "Lost messages", below).
//!
//! # Only what another process watches
//!
//! A message is sent only when the hub of another process has a subscriber
//! to its topic. Thus the relay carries more when more is watched, not
//! when more is published.
//!
//! Each relay keeps the topics of its hub in the table
//! `sokkel_live_interest`. It adds a topic when the hub has its first
//! subscriber to it, and deletes it when the last one goes. The same
//! transaction notifies the change. Each relay reads the table when it
//! starts, and after a lost connection, and then follows the changes.
//!
//! A frame that no other process wants is held for two seconds (8192
//! frames at most). If a process starts to watch its topic in that time,
//! the frame is sent. Thus a new subscriber loses nothing before the other
//! processes know of it.
//!
//! Each relay says that it is alive in `sokkel_live_relays` every
//! [`keep`](PgRelay::keep). If a relay does not say so for three of those,
//! it has stopped, and the others delete what it watched. A topic is part
//! of the key of `sokkel_live_interest`, so it must be at most 2000 bytes
//! as JSON. The relay does not announce a longer topic, and its hub does
//! not receive that topic from the other processes.
//!
//! Every process on a channel must run a relay that announces what it
//! watches (release 0.3.0 or later, sokkel-live 0.2.0). A process that
//! does not is sent nothing. Thus, upgrade every process on a channel at
//! the same time.
//!
//! # Messages over 8000 bytes
//!
//! A `NOTIFY` payload is shorter than 8000 bytes. A bigger frame is stored
//! in the table `sokkel_live_relay` (made by [`MIGRATOR`]), in the same
//! statement that notifies its id. Each process that listens reads it back
//! by that id. Compared with the payload alone, this costs:
//!
//! - one insert in the transaction that sends.
//! - one more query on every other process that listens. The process
//!   delivers the messages after it only after it has read it.
//! - the row, kept for [`keep`](PgRelay::keep) (60 seconds by default). A
//!   sweep then deletes it. Each relay runs the sweep at the same
//!   interval. The dead rows are left for autovacuum.
//!
//! The table is unlogged. Its rows are not written to the WAL or copied to
//! replicas. The table is empty after a crash, which loses only messages
//! in flight.
//!
//! A process cannot read a stored message if it reads more than `keep`
//! after the message was sent, or if the query fails. The message is then
//! lost to that process. The process logs that, and tells its hub
//! ([`Inbox::lost`]). The notification does not name the topic, so every
//! subscriber there misses a message.
//!
//! # A lost connection
//!
//! A `LISTEN` connection that drops is made again and listens again. But
//! what was notified in between is not received. When it listens again,
//! the relay tells its hub ([`Inbox::lost`]). Every subscriber there
//! misses a message ([`RecvError::Missed`](crate::RecvError::Missed)). A
//! connection served with the default
//! [`Behind::Close`](crate::socket::Behind::Close) closes, so its client
//! reconnects for what is current.
//!
//! # Lost messages
//!
//! Some messages cannot be sent: the relay's queue is full, or a send
//! fails, as when the database restarts. These messages are lost to every
//! other process.
//!
//! The relay then notifies the loss on the channel, at most every five
//! seconds. The notice names the topics of what it lost, up to 64. If
//! there are more, or if the relay did not know the topic of a frame, the
//! notice is for every topic. Every other relay that receives it tells its
//! hub ([`Inbox::lost_on`], or [`Inbox::lost`] for every topic). Thus the
//! subscribers of those topics reconnect for what is current.
//!
//! If a client must not miss a change, it must still ask for what is
//! current from time to time. A notice is not received if it is sent while
//! the connection of the other process is down. But that process then
//! tells its hub of the loss by itself.
//!
//! # Throughput
//!
//! Postgres serializes the commits of the transactions that notified. Each
//! takes one lock, for the whole server, from just before its commit until
//! it is done. Thus they commit one at a time, whatever their database or
//! channel. Other `NOTIFY`s on the server (such as the trigger of a job
//! queue) wait for the same lock.
//!
//! If the flush to disk is inside the lock, the lock allows about one such
//! commit per flush. That is almost a thousand a second where a flush
//! takes a millisecond. Thus the relay commits with `synchronous_commit`
//! off, and holds the lock for no flush. It sends what has queued in the
//! meantime as one transaction. Under load, its batches become larger, and
//! not its number of commits.
//!
//! A few hundred messages a second across the processes is well within
//! that. The ignored test `throughput` in `tests/relay.rs` measures it, on
//! a laptop's Postgres in Docker, in a release build:
//!
//! - One relay carried 50,000 small messages to another at over 130,000 a
//!   second.
//! - Eight connections that committed one notification per transaction
//!   passed 8,000 to 11,000 commits a second. The flushes were cheap
//!   there. The disk of a server is slower.
//!
//! Do not use this relay in these conditions:
//!
//! - The commits that notify on the server are near what the lock allows.
//!   This occurs when many processes relay and other transactions on the
//!   server also notify. Each of those waits for its own flush (or a
//!   synchronous replica) while it holds the lock.
//! - Some processes cannot keep up with every message. Each process
//!   receives and reads every message, even if no subscriber there reads
//!   its topic. For more than a few thousand messages a second, or for
//!   many processes, use a broker that sends a process only its topics.
//!
//! Postgres keeps notifications until every listener has read them, in a
//! queue of 8 GB at most. A listener that stops reading but keeps its
//! connection open fills the queue. Then every `NOTIFY` on the server
//! fails. The relay reads as soon as it can, but a process stopped in a
//! debugger does not.

mod interest;
mod migrate;

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio::time::MissedTickBehavior;

pub use migrate::{MIGRATIONS_TABLE, MIGRATOR};

use interest::{Interest, Lost};

use crate::relay::new_origin;
use crate::{Inbox, Relay};

/// The channel that the examples use. You can use any name that all the
/// processes agree on, up to 63 bytes.
///
/// ```
/// assert_eq!(sokkel_live::postgres::DEFAULT_CHANNEL, "sokkel_live");
/// ```
pub const DEFAULT_CHANNEL: &str = "sokkel_live";

/// How long a stored message (one over 8000 bytes) is kept for the
/// listeners to read. [`PgRelay::keep`] can change it.
///
/// ```
/// assert_eq!(sokkel_live::postgres::DEFAULT_KEEP.as_secs(), 60);
/// ```
pub const DEFAULT_KEEP: Duration = Duration::from_secs(60);

/// The frames that may wait to be sent.
const QUEUE: usize = 4096;

/// The most frames sent in one transaction.
const BATCH: usize = 256;

/// A frame of this many bytes or more is stored, and the payload is `@`,
/// the sending relay's number, `:` and the row's id; a shorter one is the
/// payload itself, after a `=`. A `NOTIFY` payload must be shorter than
/// 8000 bytes.
const STORED_FROM: i32 = 7999;

/// The longest channel name: Postgres cuts identifiers at 63 bytes.
const CHANNEL_MAX: usize = 63;

/// How long the listener waits after a failure, at first and at most.
const RETRY_FIRST: Duration = Duration::from_millis(100);
const RETRY_MOST: Duration = Duration::from_secs(10);

/// How often, at most, the relay tells the others that frames it sent were
/// lost: a database that falls behind loses frames in bursts, and each
/// notice makes the subscribers of its topics reconnect.
const NOTICE_EVERY: Duration = Duration::from_secs(5);

/// A relay not heard from for this many of its sweeps (its `keep` each) has
/// stopped without saying so: the others delete its interest.
const GONE_AFTER_SWEEPS: u32 = 3;

/// The longest topic a relay announces, in bytes. The topic is part of the
/// primary key of `sokkel_live_interest` with the channel and the relay's
/// number, and Postgres refuses an index row of more than 2704 bytes. A
/// topic of this size always fits, also when it does not compress.
const TOPIC_MOST: usize = 2000;

/// The SQLSTATE of `program_limit_exceeded`: Postgres can never keep the
/// row, as when its index row is too large.
const NEVER: &str = "54000";

/// Tells the other relays something on the channel: a notice of lost
/// frames, written whole.
const NOTIFY: &str = "SELECT pg_notify($1, $2)";

/// The relay's hub watches a topic: kept, and told; the relay is seen too,
/// so no topic is kept for a relay the others cannot tell has stopped.
const WATCH: &str = "\
WITH seen AS (
    INSERT INTO sokkel_live_relays (channel, relay) VALUES ($1, $2)
    ON CONFLICT (channel, relay) DO UPDATE SET seen_at = now()
), kept AS (
    INSERT INTO sokkel_live_interest (channel, relay, topic) VALUES ($1, $2, $3)
    ON CONFLICT DO NOTHING
)
SELECT pg_notify($1, '+' || $2 || ':' || $3)";

/// The relay's hub no longer watches a topic: deleted, and told.
const UNWATCH: &str = "\
WITH gone AS (
    DELETE FROM sokkel_live_interest WHERE channel = $1 AND relay = $2 AND topic = $3
)
SELECT pg_notify($1, '-' || $2 || ':' || $3)";

/// The relay is alive; the relays not heard from since `$3` seconds are not,
/// and their interest goes, told as `x` and the relay's number.
const SEEN: &str = "\
WITH seen AS (
    INSERT INTO sokkel_live_relays (channel, relay) VALUES ($1, $2)
    ON CONFLICT (channel, relay) DO UPDATE SET seen_at = now()
), gone AS (
    DELETE FROM sokkel_live_relays
    WHERE channel = $1 AND relay <> $2 AND seen_at < now() - make_interval(secs => $3)
    RETURNING relay
), forgotten AS (
    DELETE FROM sokkel_live_interest i USING gone WHERE i.channel = $1 AND i.relay = gone.relay
)
SELECT pg_notify($1, 'x' || relay) FROM gone";

/// The relay stops: its interest goes, and the others are told.
const LEAVE: &str = "\
WITH gone AS (
    DELETE FROM sokkel_live_relays WHERE channel = $1 AND relay = $2
), forgotten AS (
    DELETE FROM sokkel_live_interest WHERE channel = $1 AND relay = $2
)
SELECT pg_notify($1, 'x' || $2)";

/// Sends a batch of frames, in order, in one statement: each as its
/// payload, or stored and its id notified when it is too big.
const SEND: &str = "\
WITH frames AS MATERIALIZED (
    SELECT i, f,
           CASE WHEN octet_length(f) >= $3 THEN nextval('sokkel_live_relay_id_seq') END AS id
    FROM unnest($2::text[]) WITH ORDINALITY AS u(f, i)
), stored AS (
    INSERT INTO sokkel_live_relay (id, body)
    SELECT id, f FROM frames WHERE id IS NOT NULL
)
SELECT set_config('synchronous_commit', 'off', true),
       pg_notify($1, CASE WHEN id IS NULL THEN '=' || f ELSE '@' || $4 || ':' || id END)
FROM frames
ORDER BY i";

/// A [`Relay`] on Postgres `LISTEN`/`NOTIFY`. It joins every process
/// connected to the same database on the same channel. Each process
/// receives what the others publish on the topics that it watches. [The
/// module](self) says how it works and what it costs.
///
/// Make it with [`connect`](PgRelay::connect), then give it to
/// [`Hub::relayed`](crate::Hub::relayed), which starts it. When the hub is
/// dropped (its last handle and subscription), the relay sends what is
/// queued and then stops.
///
/// ```no_run
/// # async fn start(pool: sqlx::PgPool) -> Result<(), sqlx::Error> {
/// use std::time::Duration;
/// use sokkel_live::Hub;
/// use sokkel_live::postgres::PgRelay;
///
/// let relay = PgRelay::connect(&pool, "orders_live").await?.keep(Duration::from_secs(30));
/// let hub: Hub<u64, String> = Hub::relayed(64, relay);
/// # let _ = hub; Ok(()) }
/// ```
pub struct PgRelay {
    /// A number no other relay has, so that it need not read back the
    /// frames it stored itself.
    id: u64,
    channel: String,
    keep: Duration,
    /// Frames to send, each with its topic (empty when not known).
    queue: mpsc::Sender<(String, String)>,
    /// What the hub watches, and no longer, to announce in order.
    control: mpsc::UnboundedSender<Control>,
    /// What the other relays watch, and the frames held for want of it.
    interest: Arc<Mutex<Interest>>,
    /// Frames lost since the others were last told.
    lost: Arc<Mutex<Lost>>,
    /// What [`Relay::start`] sets running, until it does.
    idle: Mutex<Option<Idle>>,
    listening: Mutex<Option<AbortHandle>>,
    runtime: Handle,
}

struct Idle {
    pool: PgPool,
    listener: PgListener,
    queue: mpsc::Receiver<(String, String)>,
    control: mpsc::UnboundedReceiver<Control>,
}

/// A change in what the hub watches, or a call to announce all of it again.
enum Control {
    Watch(String),
    Unwatch(String),
    /// The others took this relay for stopped and forgot what it watches.
    Again,
}

fn lock<X>(m: &Mutex<X>) -> MutexGuard<'_, X> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Queue a frame to send, or count it lost when the queue is full.
fn queue_up(
    queue: &mpsc::Sender<(String, String)>,
    lost: &Mutex<Lost>,
    topic: String,
    frame: String,
) {
    if let Err(e) = queue.try_send((topic, frame)) {
        let (topic, _) = e.into_inner();
        lock(lost).add(&topic);
    }
}

impl PgRelay {
    /// A relay on `channel` of the database that `pool` connects to. It
    /// already listens when this returns. Thus a message that any process
    /// sends from then on reaches the hub that gets the relay. It takes
    /// one of the pool's connections for as long as the relay exists.
    ///
    /// It refuses, with [`sqlx::Error::Configuration`]:
    ///
    /// - a channel name that is empty or over 63 bytes
    /// - a database without the relay's tables (run [`MIGRATOR`] first)
    ///
    /// Call it on a Tokio runtime. The tasks of the relay run there.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_live::doc_support::with_database(|pool| async move {
    /// use sokkel_live::postgres::{MIGRATOR, PgRelay};
    ///
    /// assert!(PgRelay::connect(&pool, "live").await.is_err()); // no table yet
    /// MIGRATOR.run(&pool).await?;
    /// assert_eq!(PgRelay::connect(&pool, "live").await?.channel(), "live");
    /// assert!(PgRelay::connect(&pool, "").await.is_err());
    /// # Ok(()) }).await }
    /// ```
    pub async fn connect(pool: &PgPool, channel: &str) -> Result<PgRelay, sqlx::Error> {
        if channel.is_empty() || channel.len() > CHANNEL_MAX {
            return Err(sqlx::Error::Configuration(
                format!(
                    "a relay's channel is 1 to {CHANNEL_MAX} bytes, not {}",
                    channel.len()
                )
                .into(),
            ));
        }
        let runtime = Handle::try_current().map_err(|e| sqlx::Error::Configuration(e.into()))?;
        let tables: bool = sqlx::query_scalar(
            "SELECT to_regclass('sokkel_live_relay') IS NOT NULL
                AND to_regclass('sokkel_live_interest') IS NOT NULL
                AND to_regclass('sokkel_live_relays') IS NOT NULL",
        )
        .fetch_one(pool)
        .await?;
        if !tables {
            return Err(sqlx::Error::Configuration(
                "the relay's tables are missing: run sokkel_live::postgres::MIGRATOR first".into(),
            ));
        }
        let mut listener = PgListener::connect_with(pool).await?;
        listener.listen(channel).await?;
        let (queue, waiting) = mpsc::channel(QUEUE);
        let (control, controls) = mpsc::unbounded_channel();
        Ok(PgRelay {
            id: new_origin(),
            channel: channel.to_owned(),
            keep: DEFAULT_KEEP,
            queue,
            control,
            interest: Arc::new(Mutex::new(Interest::default())),
            lost: Arc::new(Mutex::new(Lost::default())),
            idle: Mutex::new(Some(Idle {
                pool: pool.clone(),
                listener,
                queue: waiting,
                control: controls,
            })),
            listening: Mutex::new(None),
            runtime,
        })
    }

    /// How long a message over 8000 bytes is kept for the listeners to
    /// read ([`DEFAULT_KEEP`] unless set). Make it longer than any process
    /// takes to catch up. Set the same time on every process, because each
    /// relay deletes the rows older than its own.
    ///
    /// It is also how often the relay deletes old rows and says that it is
    /// alive. If a relay does not say so for three times as long, it has
    /// stopped.
    ///
    /// ```no_run
    /// # async fn start(pool: sqlx::PgPool) -> Result<(), sqlx::Error> {
    /// use std::time::Duration;
    /// let relay = sokkel_live::postgres::PgRelay::connect(&pool, "live")
    ///     .await?
    ///     .keep(Duration::from_secs(120));
    /// assert_eq!(relay.kept(), Duration::from_secs(120));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn keep(mut self, keep: Duration) -> Self {
        self.keep = keep;
        self
    }

    /// How long a stored message is kept ([`keep`](PgRelay::keep)).
    ///
    /// ```no_run
    /// # async fn start(pool: sqlx::PgPool) -> Result<(), sqlx::Error> {
    /// let relay = sokkel_live::postgres::PgRelay::connect(&pool, "live").await?;
    /// assert_eq!(relay.kept(), sokkel_live::postgres::DEFAULT_KEEP);
    /// # Ok(()) }
    /// ```
    pub fn kept(&self) -> Duration {
        self.keep
    }

    /// The channel that the relay notifies and listens on.
    ///
    /// ```no_run
    /// # async fn start(pool: sqlx::PgPool) -> Result<(), sqlx::Error> {
    /// let relay = sokkel_live::postgres::PgRelay::connect(&pool, "live").await?;
    /// assert_eq!(relay.channel(), "live");
    /// # Ok(()) }
    /// ```
    pub fn channel(&self) -> &str {
        &self.channel
    }

    /// Send a frame now, or hold it while no other relay watches its topic.
    fn offer(&self, topic: String, frame: String) {
        // Under the interest lock, so a frame held is either released by a
        // watch that comes after it, or sent after the frames released.
        let mut interest = lock(&self.interest);
        if !topic.is_empty() && !interest.wanted(&topic) {
            interest.hold(topic, frame, Instant::now());
            return;
        }
        queue_up(&self.queue, &self.lost, topic, frame);
    }
}

impl Relay for PgRelay {
    fn send(&self, frame: String) {
        // Its topic not known: sent whatever the others watch.
        self.offer(String::new(), frame);
    }

    fn send_on(&self, topic: &str, frame: String) {
        self.offer(topic.to_owned(), frame);
    }

    fn watch(&self, topic: &str) {
        let _ = self.control.send(Control::Watch(topic.to_owned()));
    }

    fn unwatch(&self, topic: &str) {
        let _ = self.control.send(Control::Unwatch(topic.to_owned()));
    }

    fn start(&self, inbox: Inbox) {
        let Some(idle) = lock(&self.idle).take() else {
            return;
        };
        self.runtime.spawn(send(
            Sending {
                pool: idle.pool.clone(),
                relay: self.id,
                channel: self.channel.clone(),
                keep: self.keep,
                lost: self.lost.clone(),
            },
            idle.queue,
            idle.control,
        ));
        let listening = self.runtime.spawn(listen(
            Listening {
                pool: idle.pool,
                relay: self.id,
                channel: self.channel.clone(),
                inbox,
                interest: self.interest.clone(),
                queue: self.queue.clone(),
                lost: self.lost.clone(),
                control: self.control.clone(),
            },
            idle.listener,
        ));
        *lock(&self.listening) = Some(listening.abort_handle());
    }
}

impl Drop for PgRelay {
    fn drop(&mut self) {
        // The sender stops by itself once the queue is empty and closed,
        // and deletes the relay's interest as it goes.
        if let Some(listening) = lock(&self.listening).take() {
            listening.abort();
        }
    }
}

impl fmt::Debug for PgRelay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PgRelay")
            .field("channel", &self.channel)
            .field("keep", &self.keep)
            .field("started", &lock(&self.idle).is_none())
            .finish_non_exhaustive()
    }
}

/// What the sending task holds.
struct Sending {
    pool: PgPool,
    relay: u64,
    channel: String,
    keep: Duration,
    lost: Arc<Mutex<Lost>>,
}

/// Send what is queued, in batches, and announce what the hub watches,
/// until the relay is dropped; then delete its interest. Every `keep`, say
/// the relay is alive, forget relays that are not, and delete stored frames
/// older than `keep`; every [`NOTICE_EVERY`], tell the others of frames
/// lost.
async fn send(
    s: Sending,
    mut queue: mpsc::Receiver<(String, String)>,
    mut control: mpsc::UnboundedReceiver<Control>,
) {
    let me = s.relay.to_string();
    let every = s.keep.max(Duration::from_millis(100));
    let mut sweep = tokio::time::interval(every);
    sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut notice = tokio::time::interval(NOTICE_EVERY);
    notice.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let gone_after = (every * GONE_AFTER_SWEEPS).as_secs_f64();
    let mut batch: Vec<(String, String)> = Vec::with_capacity(BATCH);
    // Announcements not yet made, in order: one that fails is tried again,
    // unless the database can never take it.
    let mut announcing: VecDeque<Control> = VecDeque::new();
    // What the hub watches, to announce again should the others forget it.
    let mut mine: HashSet<String> = HashSet::new();
    loop {
        while let Some(change) = announcing.front() {
            if !announce(&s, &me, change).await {
                break;
            }
            announcing.pop_front();
        }
        tokio::select! {
            biased;
            Some(change) = control.recv() => match change {
                Control::Again => {
                    announcing.extend(mine.iter().cloned().map(Control::Watch));
                }
                Control::Watch(topic) => {
                    mine.insert(topic.clone());
                    announcing.push_back(Control::Watch(topic));
                }
                Control::Unwatch(topic) => {
                    mine.remove(&topic);
                    announcing.push_back(Control::Unwatch(topic));
                }
            },
            received = queue.recv_many(&mut batch, BATCH) => {
                if received == 0 {
                    leave(&s, &me).await;
                    return;
                }
                let (topics, frames): (Vec<String>, Vec<String>) = batch.drain(..).unzip();
                for run in distinct(&frames) {
                    let sent = sqlx::query(SEND)
                        .bind(&s.channel)
                        .bind(&frames[run.clone()])
                        .bind(STORED_FROM)
                        .bind(&me)
                        .execute(&s.pool)
                        .await;
                    if let Err(e) = sent {
                        tracing::warn!(error = %e, messages = run.len(), "relaying messages failed: they were not relayed");
                        let mut lost = lock(&s.lost);
                        for topic in &topics[run] {
                            lost.add(topic);
                        }
                    }
                }
            }
            _ = notice.tick() => tell_lost(&s).await,
            _ = sweep.tick() => {
                let swept = sqlx::query(
                    "DELETE FROM sokkel_live_relay WHERE created_at < now() - make_interval(secs => $1)",
                )
                .bind(s.keep.as_secs_f64())
                .execute(&s.pool)
                .await;
                if let Err(e) = swept {
                    tracing::warn!(error = %e, "deleting the relay's old stored messages failed");
                }
                let seen = sqlx::query(SEEN)
                    .bind(&s.channel)
                    .bind(&me)
                    .bind(gone_after)
                    .execute(&s.pool)
                    .await;
                if let Err(e) = seen {
                    tracing::warn!(error = %e, "saying the relay is alive failed");
                }
            }
        }
    }
}

/// Tell the other relays what the hub now watches, or no longer; whether
/// that was done (or cannot be, and was given up).
async fn announce(s: &Sending, me: &str, change: &Control) -> bool {
    let (statement, topic) = match change {
        Control::Watch(topic) => (WATCH, topic),
        Control::Unwatch(topic) => (UNWATCH, topic),
        Control::Again => return true,
    };
    if topic.len() > TOPIC_MOST {
        tracing::warn!(
            bytes = topic.len(),
            "a topic too long to announce: its messages are not received from the other processes"
        );
        return true;
    }
    match sqlx::query(statement)
        .bind(&s.channel)
        .bind(me)
        .bind(topic)
        .execute(&s.pool)
        .await
    {
        Ok(_) => true,
        // The same statement fails each time. The relay gives it up, so
        // that it does not hold the announcements after it.
        Err(e) if is_never(&e) => {
            tracing::warn!(
                error = %e,
                bytes = topic.len(),
                "the database can never keep this topic: its messages are not received from the other processes"
            );
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "announcing what the relay's hub watches failed: it is tried again");
            false
        }
    }
}

/// Whether the database refused the statement for a limit of its own
/// ([`NEVER`]). A fault that can go away, such as a lost connection, is not
/// one.
fn is_never(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .is_some_and(|code| code == NEVER)
}

/// Tell the other relays of the frames lost since they were last told.
async fn tell_lost(s: &Sending) {
    let lost = std::mem::take(&mut *lock(&s.lost));
    if lost.is_empty() {
        return;
    }
    let told = sqlx::query(NOTIFY)
        .bind(&s.channel)
        .bind(lost.notice(s.relay))
        .execute(&s.pool)
        .await;
    match told {
        Ok(_) => tracing::warn!(
            messages = lost.frames,
            "the relay lost messages it could not send: the other relays were told"
        ),
        Err(e) => {
            tracing::warn!(error = %e, "telling the other relays of lost messages failed: it is tried again");
            // Owed still, and now for every topic: which were lost is not
            // worth keeping apart.
            let mut owed = lock(&s.lost);
            owed.add("");
            owed.frames += lost.frames;
        }
    }
}

/// Delete the relay's interest and tell the others it is gone.
async fn leave(s: &Sending, me: &str) {
    let left = sqlx::query(LEAVE)
        .bind(&s.channel)
        .bind(me)
        .execute(&s.pool)
        .await;
    if let Err(e) = left {
        tracing::warn!(error = %e, "the relay stopping could not say so: the others forget it later");
    }
}

/// What the listening task holds.
struct Listening {
    pool: PgPool,
    relay: u64,
    channel: String,
    inbox: Inbox,
    interest: Arc<Mutex<Interest>>,
    queue: mpsc::Sender<(String, String)>,
    lost: Arc<Mutex<Lost>>,
    control: mpsc::UnboundedSender<Control>,
}

impl Listening {
    /// Send frames released for a relay that now watches their topic.
    fn release(&self, frames: Vec<(String, String)>) {
        for (topic, frame) in frames {
            queue_up(&self.queue, &self.lost, topic, frame);
        }
    }

    /// Read afresh what the other relays watch: at the start, and after
    /// the connection was lost, when changes may have been missed.
    async fn refresh(&self) -> Result<(), sqlx::Error> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT relay, topic FROM sokkel_live_interest WHERE channel = $1 AND relay <> $2",
        )
        .bind(&self.channel)
        .bind(self.relay.to_string())
        .fetch_all(&self.pool)
        .await?;
        let rows = rows
            .into_iter()
            .filter_map(|(relay, topic)| Some((relay.parse().ok()?, topic)))
            .collect();
        // Released under the lock, so later frames of the topic follow them.
        let mut interest = lock(&self.interest);
        let released = interest.replace(rows, Instant::now());
        self.release(released);
        Ok(())
    }
}

/// Hand each notification to the hub, until the hub is closed or the
/// relay dropped. A connection that was lost is made again before
/// anything else, and the hub is told what it missed
/// ([`Inbox::lost`]) once it listens again, so that clients which
/// reconnect get what is current; what the other relays watch is read
/// afresh then too.
async fn listen(l: Listening, mut listener: PgListener) {
    let mut wait = RETRY_FIRST;
    let mut lost = false;
    let mut stale = true;
    while !l.inbox.is_closed() {
        if lost {
            // Any query on the listener connects it again and listens on
            // its channels; `try_recv` would do so too, but say nothing
            // until a notification came.
            match sqlx::query("SELECT 1").execute(&mut listener).await {
                Ok(_) => {
                    lost = false;
                    stale = true;
                    wait = RETRY_FIRST;
                    told(&l.inbox);
                }
                Err(sqlx::Error::PoolClosed) => return,
                Err(e) => {
                    tracing::warn!(error = %e, "listening for relayed messages again failed; trying again");
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(RETRY_MOST);
                }
            }
            continue;
        }
        if stale {
            match l.refresh().await {
                Ok(()) => stale = false,
                Err(sqlx::Error::PoolClosed) => return,
                Err(e) => {
                    tracing::warn!(error = %e, "reading what the other relays watch failed; trying again");
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(RETRY_MOST);
                    continue;
                }
            }
        }
        match listener.try_recv().await {
            Ok(Some(notification)) => arrive(&l, notification.payload()).await,
            // Made again before it returned (sqlx's eager reconnect).
            Ok(None) => {
                stale = true;
                told(&l.inbox);
            }
            Err(sqlx::Error::PoolClosed) => return,
            Err(e) => {
                tracing::warn!(error = %e, "listening for relayed messages failed; trying again");
                lost = true;
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(RETRY_MOST);
            }
        }
    }
}

/// Tell the hub that messages sent while its connection was lost did not
/// reach it, and log it.
fn told(inbox: &Inbox) {
    let subscribers = inbox.lost();
    tracing::warn!(
        subscribers,
        "the relay's LISTEN connection was lost and made again: messages sent meanwhile were not received, and the subscribers were told"
    );
}

/// `relay:rest` from a payload's body, the relay as its number.
fn relay_and(body: &str) -> Option<(u64, &str)> {
    let (relay, rest) = body.split_once(':')?;
    Some((relay.parse().ok()?, rest))
}

/// Act on one notification: a frame to deliver (the payload itself, or the
/// stored frame it names, unless this relay stored it, since the hub would
/// ignore it), what another relay watches, a relay gone, or frames another
/// relay lost.
async fn arrive(l: &Listening, payload: &str) {
    let inbox = &l.inbox;
    let delivered = if let Some(frame) = payload.strip_prefix('=') {
        inbox.deliver(frame)
    } else if let Some(body) = payload.strip_prefix('+') {
        if let Some((by, topic)) = relay_and(body).filter(|(by, _)| *by != l.relay) {
            let mut interest = lock(&l.interest);
            let released = interest.watch(by, topic, Instant::now());
            l.release(released);
        }
        return;
    } else if let Some(body) = payload.strip_prefix('-') {
        if let Some((by, topic)) = relay_and(body).filter(|(by, _)| *by != l.relay) {
            lock(&l.interest).unwatch(by, topic);
        }
        return;
    } else if let Some(by) = payload.strip_prefix('x') {
        match by.parse::<u64>() {
            // Taken for stopped, as after a long stall: say again what the
            // hub watches, or the others would send it nothing.
            Ok(by) if by == l.relay => {
                tracing::warn!(
                    "the other relays took this one for stopped: what its hub watches is announced again"
                );
                let _ = l.control.send(Control::Again);
            }
            Ok(by) => lock(&l.interest).forget(by),
            Err(_) => {}
        }
        return;
    } else if let Some(body) = payload.strip_prefix('!') {
        // Another relay lost frames it sent: their subscribers here missed them.
        let (by, topics) = match body.split_once(':') {
            Some((by, topics)) => (by, Some(topics)),
            None => (body, None),
        };
        if by.parse::<u64>().is_ok_and(|by| by != l.relay) {
            let named: Option<Vec<String>> = topics.and_then(|t| {
                let values: Vec<serde_json::Value> = serde_json::from_str(t).ok()?;
                Some(values.iter().map(serde_json::Value::to_string).collect())
            });
            let subscribers = match named {
                Some(named) => {
                    let named: Vec<&str> = named.iter().map(String::as_str).collect();
                    inbox.lost_on(&named)
                }
                None => inbox.lost(),
            };
            tracing::warn!(
                subscribers,
                "another relay lost messages it sent: their subscribers were told"
            );
        }
        return;
    } else if let Some((by, id)) = stored(payload) {
        if by == l.relay {
            return;
        }
        let stored: Result<Option<String>, _> =
            sqlx::query_scalar("SELECT body FROM sokkel_live_relay WHERE id = $1")
                .bind(id)
                .fetch_optional(&l.pool)
                .await;
        match stored {
            Ok(Some(frame)) => inbox.deliver(&frame),
            // Its topic is in the frame that was not read, so every
            // subscriber is told.
            Ok(None) => {
                let subscribers = inbox.lost();
                tracing::warn!(
                    id,
                    subscribers,
                    "a relayed message was deleted before it was read: it was older than the relay's keep, and the subscribers were told"
                );
                return;
            }
            Err(e) => {
                let subscribers = inbox.lost();
                tracing::warn!(
                    error = %e,
                    id,
                    subscribers,
                    "reading a stored relayed message failed: the subscribers were told"
                );
                return;
            }
        }
    } else {
        tracing::warn!("a notification on the relay's channel that no relay sent");
        return;
    };
    if let Err(e) = delivered {
        tracing::warn!(error = %e, "a relayed message this hub cannot read: do hubs of other types share the channel?");
    }
}

/// The runs of `frames` in which no frame repeats: Postgres delivers
/// identical notifications of one transaction only once, so a repeated
/// frame goes in the next transaction.
fn distinct(frames: &[String]) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut start = 0;
    let mut seen = HashSet::new();
    for (i, frame) in frames.iter().enumerate() {
        if !seen.insert(frame.as_str()) {
            runs.push(start..i);
            start = i;
            seen.clear();
            seen.insert(frame.as_str());
        }
    }
    if start < frames.len() {
        runs.push(start..frames.len());
    }
    runs
}

/// The relay and row of a stored frame's payload, `@relay:id`.
fn stored(payload: &str) -> Option<(u64, i64)> {
    let (relay, id) = payload.strip_prefix('@')?.split_once(':')?;
    Some((relay.parse().ok()?, id.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(of: &[&str]) -> Vec<String> {
        of.iter().map(|f| (*f).to_owned()).collect()
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn a_repeated_frame_starts_the_next_transaction() {
        assert_eq!(distinct(&frames(&["a", "b", "c"])), [0..3]);
        assert_eq!(
            distinct(&frames(&["a", "b", "a", "a", "c"])),
            [0..2, 2..3, 3..5]
        );
        assert!(distinct(&[]).is_empty());
    }

    #[test]
    fn a_stored_payload_names_its_relay_and_row() {
        assert_eq!(stored("@18446744073709551615:42"), Some((u64::MAX, 42)));
        assert_eq!(stored("@1"), None);
        assert_eq!(stored("={}"), None);
    }
}
