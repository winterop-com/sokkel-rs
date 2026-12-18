//! A relay between the hubs of several processes on one Postgres database:
//! [`PgRelay`], on `LISTEN`/`NOTIFY`.
//!
//! Each process connects a relay to the database the servers share, on a
//! channel they agree on, and makes its hub with it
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
//! [`Hub::publish`](crate::Hub::publish) queues each message's frame for
//! the relay and returns; it never waits on the database. A task sends
//! what is queued with `pg_notify` on the channel, as many frames as have
//! queued (up to 256) in one statement, so one transaction, with
//! `synchronous_commit` off for it (a relayed message is not worth a wait
//! for the disk). Another task holds a connection that `LISTEN`s on the
//! channel and hands each notification to the hub, which publishes what
//! came from the other processes and ignores its own.
//!
//! The relay takes one connection of the pool for good, to listen, and
//! others for a moment to send, to read a stored message and to delete
//! old ones. Size the pool for them.
//!
//! The queue holds 4096 frames. Should the database fall that far behind,
//! further messages are not relayed: the relay logs how many it lost and
//! tells the other processes (see "Lost messages", below).
//!
//! # Messages over 8000 bytes
//!
//! A `NOTIFY` payload is shorter than 8000 bytes. A bigger frame is
//! stored in the table `sokkel_live_relay` (made by [`MIGRATOR`]) in the
//! same statement that notifies its id, and each listening process reads
//! it back by that id. What that costs, against the payload alone:
//!
//! - one insert in the sending transaction, and one more query on every
//!   other listening process, which delivers the messages after it only
//!   once it has read it;
//! - the row, kept for [`keep`](PgRelay::keep) (60 seconds by default),
//!   then deleted by a sweep each relay runs as often, and the dead rows
//!   that leaves for autovacuum.
//!
//! The table is unlogged: its rows are not written to the WAL nor copied
//! to replicas, and it is emptied after a crash, which loses only
//! messages in flight. A process that reads a stored message more than
//! `keep` after it was sent finds it gone and logs that.
//!
//! # A lost connection
//!
//! A `LISTEN` connection that drops is made again and listens again, but
//! what was notified in between is not received. Once it listens again,
//! the relay tells its hub ([`Inbox::lost`]): every subscriber there
//! misses a message ([`RecvError::Missed`](crate::RecvError::Missed)), and
//! a connection served with the default
//! [`Behind::Close`](crate::socket::Behind::Close) closes, so its client
//! reconnects for what is current.
//!
//! # Lost messages
//!
//! Messages a relay could not send (its queue full, or a send that failed,
//! as when the database restarts) are lost to every other process. The
//! relay then notifies that on the channel, once it can, and every other
//! relay that hears it tells its hub ([`Inbox::lost`]) as for a lost
//! connection, so their clients reconnect for what is current. A client
//! that must not miss a change still asks for what is current from time
//! to time: a notice sent while the other process's own connection was
//! down is not received either, though that loss is told by itself.
//!
//! # Throughput
//!
//! Postgres serializes the commits of the transactions that notified:
//! each takes one lock, for the whole server, from just before its commit
//! until it is done, so they commit one at a time, whatever their
//! database or channel; other `NOTIFY`s on the server (a job queue's
//! trigger, say) wait on the same lock. With the flush to disk inside it,
//! the lock allows about one such commit per flush: near a thousand a
//! second where a flush takes a millisecond. So the relay commits with
//! `synchronous_commit` off, holding the lock for no flush, and sends what
//! has queued meanwhile as one transaction, so under load its batches
//! grow rather than its commits.
//!
//! A few hundred messages a second across the processes is well within
//! that. The ignored test `throughput` in `tests/relay.rs` measures it: on
//! a laptop's Postgres in Docker, in a release build, one relay carried
//! 50,000 small messages to another at over 130,000 a second, and eight
//! connections committing one notification per transaction passed 8,000
//! to 11,000 commits a second (with cheap flushes; a server's disk is
//! slower).
//!
//! It stops being fine:
//!
//! - when the server's notifying commits near what the lock allows: many
//!   processes relaying, with other transactions on the server notifying
//!   too, each of those waiting out its own flush (or a synchronous
//!   replica) while it holds the lock;
//! - when every process cannot keep up with every message: each process
//!   receives and reads every message, whether or not anyone there reads
//!   its topic. Past a few thousand messages a second, or for many
//!   processes, a broker that sends a process only its topics is the
//!   better relay.
//!
//! Postgres keeps notifications until every listener has read them, in a
//! queue of 8 GB at most; a listener that stops reading but keeps its
//! connection open fills it, and then every `NOTIFY` on the server fails.
//! The relay reads as soon as it can, but a process stopped in a debugger
//! does this.

mod migrate;

use std::collections::HashSet;
use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgListener;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio::time::MissedTickBehavior;

pub use migrate::{MIGRATIONS_TABLE, MIGRATOR};

use crate::relay::new_origin;
use crate::{Inbox, Relay};

/// The channel the examples use: any name all the processes agree on will
/// do, up to 63 bytes.
///
/// ```
/// assert_eq!(sokkel_live::postgres::DEFAULT_CHANNEL, "sokkel_live");
/// ```
pub const DEFAULT_CHANNEL: &str = "sokkel_live";

/// How long a stored message (one over 8000 bytes) is kept for the
/// listeners to read, unless [`PgRelay::keep`] says otherwise.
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

/// Tells the other relays on the channel that messages this one sent were
/// lost: `!` and the relay's id.
const LOST: &str = "SELECT pg_notify($1, '!' || $2)";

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

/// A [`Relay`] on Postgres `LISTEN`/`NOTIFY`: every process connected to
/// the same database on the same channel hears what each publishes. See
/// [the module](self) for how it works and what it costs.
///
/// Made with [`connect`](PgRelay::connect), then given to
/// [`Hub::relayed`](crate::Hub::relayed), which starts it. Dropping the hub
/// (its last handle and subscription) stops it, once what is queued is
/// sent.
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
    queue: mpsc::Sender<String>,
    /// Frames the queue was too full to take, since the sender last said.
    dropped: Arc<AtomicU64>,
    /// What [`Relay::start`] sets running, until it does.
    idle: Mutex<Option<Idle>>,
    listening: Mutex<Option<AbortHandle>>,
    runtime: Handle,
}

struct Idle {
    pool: PgPool,
    listener: PgListener,
    queue: mpsc::Receiver<String>,
}

fn lock<X>(m: &Mutex<X>) -> MutexGuard<'_, X> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl PgRelay {
    /// A relay on `channel` of the database `pool` connects to, listening
    /// already when this returns: a message any process sends from then on
    /// reaches the hub the relay is given to. Takes one of the pool's
    /// connections for as long as the relay lives.
    ///
    /// Refuses a channel name that is empty or over 63 bytes, and a
    /// database without the relay's table (run [`MIGRATOR`] first), with
    /// [`sqlx::Error::Configuration`]; must be called on a Tokio runtime,
    /// where the relay's tasks will run.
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
        let table: Option<String> =
            sqlx::query_scalar("SELECT to_regclass('sokkel_live_relay')::text")
                .fetch_one(pool)
                .await?;
        if table.is_none() {
            return Err(sqlx::Error::Configuration(
                "the relay's table is missing: run sokkel_live::postgres::MIGRATOR first".into(),
            ));
        }
        let mut listener = PgListener::connect_with(pool).await?;
        listener.listen(channel).await?;
        let (queue, waiting) = mpsc::channel(QUEUE);
        Ok(PgRelay {
            id: new_origin(),
            channel: channel.to_owned(),
            keep: DEFAULT_KEEP,
            queue,
            dropped: Arc::new(AtomicU64::new(0)),
            idle: Mutex::new(Some(Idle {
                pool: pool.clone(),
                listener,
                queue: waiting,
            })),
            listening: Mutex::new(None),
            runtime,
        })
    }

    /// How long a message over 8000 bytes is kept for the listeners to
    /// read ([`DEFAULT_KEEP`] unless set): longer than any process takes to
    /// catch up, and the same on every process, since each relay deletes
    /// the rows older than its own. Also how often it does that.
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

    /// The channel the relay notifies and listens on.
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
}

impl Relay for PgRelay {
    fn send(&self, frame: String) {
        if self.queue.try_send(frame).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn start(&self, inbox: Inbox) {
        let Some(idle) = lock(&self.idle).take() else {
            return;
        };
        self.runtime.spawn(send(
            idle.pool.clone(),
            self.id,
            self.channel.clone(),
            idle.queue,
            self.keep,
            self.dropped.clone(),
        ));
        let listening = self
            .runtime
            .spawn(listen(idle.pool, self.id, idle.listener, inbox));
        *lock(&self.listening) = Some(listening.abort_handle());
    }
}

impl Drop for PgRelay {
    fn drop(&mut self) {
        // The sender stops by itself once the queue is empty and closed.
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

/// Send what is queued, in batches, until the relay is dropped; delete
/// stored frames older than `keep`, every `keep`.
async fn send(
    pool: PgPool,
    relay: u64,
    channel: String,
    mut queue: mpsc::Receiver<String>,
    keep: Duration,
    dropped: Arc<AtomicU64>,
) {
    let mut sweep = tokio::time::interval(keep.max(Duration::from_millis(100)));
    sweep.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut frames = Vec::with_capacity(BATCH);
    // Messages were lost and the other relays not yet told.
    let mut owed = false;
    loop {
        tokio::select! {
            received = queue.recv_many(&mut frames, BATCH) => {
                if received == 0 {
                    return;
                }
                for batch in distinct(&frames) {
                    let sent = sqlx::query(SEND)
                        .bind(&channel)
                        .bind(&frames[batch.clone()])
                        .bind(STORED_FROM)
                        .bind(relay.to_string())
                        .execute(&pool)
                        .await;
                    if let Err(e) = sent {
                        tracing::warn!(error = %e, messages = batch.len(), "relaying messages failed: they were not relayed");
                        owed = true;
                    }
                }
                frames.clear();
                let lost = dropped.swap(0, Ordering::Relaxed);
                if lost > 0 {
                    tracing::warn!(messages = lost, "the relay's queue was full: messages were not relayed");
                    owed = true;
                }
                if owed {
                    owed = !tell_lost(&pool, &channel, relay).await;
                }
            }
            _ = sweep.tick() => {
                let swept = sqlx::query(
                    "DELETE FROM sokkel_live_relay WHERE created_at < now() - make_interval(secs => $1)",
                )
                .bind(keep.as_secs_f64())
                .execute(&pool)
                .await;
                if let Err(e) = swept {
                    tracing::warn!(error = %e, "deleting the relay's old stored messages failed");
                }
                // Messages dropped since the last batch, with nothing queued after them.
                if dropped.load(Ordering::Relaxed) > 0 {
                    let lost = dropped.swap(0, Ordering::Relaxed);
                    tracing::warn!(messages = lost, "the relay's queue was full: messages were not relayed");
                    owed = true;
                }
                if owed {
                    owed = !tell_lost(&pool, &channel, relay).await;
                }
            }
        }
    }
}

/// Tell the other relays on the channel that messages this one sent were
/// lost; whether that was sent.
async fn tell_lost(pool: &PgPool, channel: &str, relay: u64) -> bool {
    let told = sqlx::query(LOST)
        .bind(channel)
        .bind(relay.to_string())
        .execute(pool)
        .await;
    if let Err(e) = &told {
        tracing::warn!(error = %e, "telling the other relays of lost messages failed: it is tried again");
    }
    told.is_ok()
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

/// Hand each notification to the hub, until the hub is closed or the
/// relay dropped. A connection that was lost is made again before
/// anything else, and the hub is told what it missed
/// ([`Inbox::lost`]) once it listens again, so that clients which
/// reconnect then miss nothing more.
async fn listen(pool: PgPool, relay: u64, mut listener: PgListener, inbox: Inbox) {
    let mut wait = RETRY_FIRST;
    let mut lost = false;
    while !inbox.is_closed() {
        if lost {
            // Any query on the listener connects it again and listens on
            // its channels; `try_recv` would do so too, but say nothing
            // until a notification came.
            match sqlx::query("SELECT 1").execute(&mut listener).await {
                Ok(_) => {
                    lost = false;
                    wait = RETRY_FIRST;
                    told(&inbox);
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
        match listener.try_recv().await {
            Ok(Some(notification)) => {
                arrive(&pool, relay, &inbox, notification.payload()).await;
            }
            // Made again before it returned (sqlx's eager reconnect).
            Ok(None) => told(&inbox),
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

/// Deliver one notification's frame: the payload itself, or the stored
/// frame it names, unless this relay stored it (the hub would ignore it).
async fn arrive(pool: &PgPool, relay: u64, inbox: &Inbox, payload: &str) {
    let delivered = if let Some(frame) = payload.strip_prefix('=') {
        inbox.deliver(frame)
    } else if let Some(by) = payload.strip_prefix('!') {
        // Another relay lost messages it sent: this hub's subscribers missed them.
        if by.parse::<u64>().is_ok_and(|by| by != relay) {
            let subscribers = inbox.lost();
            tracing::warn!(
                subscribers,
                "another relay lost messages it sent: the subscribers were told"
            );
        }
        return;
    } else if let Some((by, id)) = stored(payload) {
        if by == relay {
            return;
        }
        let stored: Result<Option<String>, _> =
            sqlx::query_scalar("SELECT body FROM sokkel_live_relay WHERE id = $1")
                .bind(id)
                .fetch_optional(pool)
                .await;
        match stored {
            Ok(Some(frame)) => inbox.deliver(&frame),
            Ok(None) => {
                tracing::warn!(
                    id,
                    "a relayed message was deleted before it was read: it was older than the relay's keep"
                );
                return;
            }
            Err(e) => {
                tracing::warn!(error = %e, id, "reading a stored relayed message failed");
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
