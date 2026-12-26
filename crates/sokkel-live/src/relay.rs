//! The relay: what carries the messages a hub publishes to the hubs of the
//! other processes, and back.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Carries frames between the hubs of several processes. Thus a message
/// published on any of them reaches the subscribers on all of them.
///
/// A relay does not know about topics or messages. The hub writes each
/// message that it publishes as a frame, a JSON text, and gives it to
/// [`send`](Relay::send). The relay brings every frame that any hub on it
/// sent, this one's own included, to the [`Inbox`] of each hub. The hub
/// reads the frame back and publishes it to its own subscribers. It
/// ignores a frame that it sent itself, because it delivered its own
/// messages when they were published. Thus a local subscriber receives
/// each message once, even if the relay echoes it.
///
/// [`postgres::PgRelay`](crate::postgres::PgRelay) (the `postgres`
/// feature) is a relay on Postgres `LISTEN`/`NOTIFY`. Another transport (a
/// message broker, Redis's publish and subscribe) implements the methods,
/// and the hub does not change.
///
/// A relay can send only what another process watches. The hub tells it
/// which topics it holds ([`watch`](Relay::watch) and
/// [`unwatch`](Relay::unwatch)), and gives it each frame with its topic
/// ([`send_on`](Relay::send_on)). A relay that ignores them sends
/// everything. This is correct, but costs more.
///
/// A relay can know that it missed frames for its hub (a connection that
/// dropped and was made again). It says so with [`Inbox::lost`], or with
/// [`Inbox::lost_on`] when it knows their topics. Those subscribers then
/// miss a message ([`RecvError::Missed`](crate::RecvError::Missed)). A
/// connection served with [`Behind::Close`](crate::socket::Behind::Close),
/// the default, closes, so its client reconnects for what is current.
///
/// A relay can also lose its own frames (a queue that was full, a database
/// that did not answer). It must tell the others, as the relay on Postgres
/// does, or at least log the loss. If a client must not miss anything, it
/// must also ask for what is current from time to time.
///
/// This relay in one process delivers at once. It connects hubs as if they
/// were on several servers:
///
/// ```
/// use std::sync::{Arc, Mutex};
/// use sokkel_live::{Hub, Inbox, Relay};
///
/// /// Every hub on the wire hears every frame.
/// #[derive(Clone, Default)]
/// struct Wire(Arc<Mutex<Vec<Inbox>>>);
///
/// impl Relay for Wire {
///     // Every frame goes everywhere: nothing to tell of what is watched.
///     fn watch(&self, _: &str) {}
///     fn unwatch(&self, _: &str) {}
///
///     fn send(&self, frame: String) {
///         for inbox in self.0.lock().unwrap().iter() {
///             let _ = inbox.deliver(&frame);
///         }
///     }
///
///     fn start(&self, inbox: Inbox) {
///         self.0.lock().unwrap().push(inbox);
///     }
/// }
///
/// let wire = Wire::default();
/// let east: Hub<String, String> = Hub::relayed(64, wire.clone());
/// let west: Hub<String, String> = Hub::relayed(64, wire);
/// let mut on_east = east.subscribe(["news".to_owned()]);
/// let mut on_west = west.subscribe(["news".to_owned()]);
///
/// east.publish(&"news".to_owned(), "it rained".to_owned());
/// for sub in [&mut on_east, &mut on_west] {
///     let delivery = sub.try_recv().unwrap();
///     assert_eq!((delivery.seq, delivery.message.as_str()), (1, "it rained"));
///     // Once: east did not deliver its own message again when it came back.
///     assert!(sub.try_recv().is_err());
/// }
/// ```
pub trait Relay: Send + Sync + 'static {
    /// Sends `frame` to the hubs on every process on the relay. The
    /// sender's own hub can be included or not, because a hub ignores its
    /// own frames.
    ///
    /// [`Hub::publish`](crate::Hub::publish) calls it, so it must not
    /// wait. Queue the frame for a task of the relay's own. When the queue
    /// is full, drop the frame and report that, but do not block.
    ///
    /// Each frame is a JSON object that the hub writes. A relay carries it
    /// as it is. An example is the relay on Postgres:
    ///
    /// ```
    /// # use sokkel_live::{Inbox, Relay};
    /// # struct Queued(tokio::sync::mpsc::Sender<String>);
    /// # impl Relay for Queued {
    /// # fn watch(&self, _: &str) {}
    /// # fn unwatch(&self, _: &str) {}
    /// fn send(&self, frame: String) {
    ///     // The relay's task sends what is queued; a full queue loses the frame.
    ///     let _ = self.0.try_send(frame);
    /// }
    /// # fn start(&self, _: Inbox) {}
    /// # }
    /// ```
    fn send(&self, frame: String);

    /// Sends `frame`, a message published on `topic` (the topic as JSON),
    /// as [`send`](Relay::send) does. The hub calls this one. A relay that
    /// sends only what another process watches reads the topic here.
    ///
    /// By default, it sends the frame whatever its topic. This is always
    /// correct, but can send more than necessary. A relay that wraps
    /// another must pass this on too.
    fn send_on(&self, topic: &str, frame: String) {
        let _ = topic;
        self.send(frame);
    }

    /// The hub has its first subscriber to `topic` (the topic as JSON). A
    /// relay that sends only what is watched tells the other processes, so
    /// that they send this one its messages. It is called in order with
    /// [`unwatch`](Relay::unwatch) for each topic, so it must not wait.
    ///
    /// There is no default. A relay that wraps another (such as to hold
    /// frames while it connects) must pass this on. If it does not, the
    /// processes that send only what is watched send its hub nothing. A
    /// relay that carries every frame everywhere does nothing here.
    fn watch(&self, topic: &str);

    /// The hub's last subscriber to `topic` (the topic as JSON) has gone.
    /// Pass it on as you pass on [`watch`](Relay::watch).
    fn unwatch(&self, topic: &str);

    /// Brings every frame that any process sends on the relay from now on
    /// to `inbox`, until the relay is dropped. The hub that gets the relay
    /// ([`Hub::relayed`](crate::Hub::relayed)) calls it once, before
    /// anything is sent. If a relay runs a task to receive, it starts the
    /// task here.
    ///
    /// ```
    /// # use std::sync::Mutex;
    /// # use sokkel_live::{Inbox, Relay};
    /// # struct Keeps(Mutex<Option<Inbox>>);
    /// # impl Relay for Keeps {
    /// # fn watch(&self, _: &str) {}
    /// # fn unwatch(&self, _: &str) {}
    /// # fn send(&self, _: String) {}
    /// fn start(&self, inbox: Inbox) {
    ///     // Kept for the task (here, the send) that receives frames.
    ///     *self.0.lock().unwrap() = Some(inbox);
    /// }
    /// # }
    /// ```
    fn start(&self, inbox: Inbox);
}

/// Where a [`Relay`] brings the frames that it receives: the hub that it
/// was given to. An inbox does not keep the hub open.
///
/// ```
/// use std::sync::{Arc, Mutex};
/// use sokkel_live::{Hub, Inbox, Relay};
///
/// #[derive(Clone, Default)]
/// struct Held(Arc<Mutex<Option<Inbox>>>);
/// impl Relay for Held {
///     fn watch(&self, _: &str) {}
///     fn unwatch(&self, _: &str) {}
///     fn send(&self, _: String) {}
///     fn start(&self, inbox: Inbox) {
///         *self.0.lock().unwrap() = Some(inbox);
///     }
/// }
///
/// let held = Held::default();
/// let hub: Hub<String, u32> = Hub::relayed(8, held.clone());
/// let mut sub = hub.subscribe(["n".to_owned()]);
///
/// // A frame another process's hub sent, as the relay brings it.
/// let frame = r#"{"origin":1,"topic":"n","message":7}"#;
/// let inbox = held.0.lock().unwrap().take().unwrap();
/// assert_eq!(inbox.deliver(frame).unwrap(), 1);
/// assert_eq!(sub.try_recv().unwrap().message, 7);
///
/// drop((sub, hub));
/// assert!(inbox.is_closed());
/// ```
pub struct Inbox {
    hub: Box<dyn Receive>,
}

/// The hub's side of an [`Inbox`].
pub(crate) trait Receive: Send + Sync {
    fn receive(&self, frame: &str) -> Result<usize, serde_json::Error>;
    fn lost(&self) -> usize;
    fn lost_on(&self, topics: &[&str]) -> usize;
    fn is_closed(&self) -> bool;
}

impl Inbox {
    pub(crate) fn new(hub: impl Receive + 'static) -> Self {
        Inbox { hub: Box::new(hub) }
    }

    /// Publishes what `frame` carries to the hub's subscribers, and says
    /// how many there were, as [`Hub::publish`](crate::Hub::publish) does.
    ///
    /// Two sorts of frame are delivered to no subscriber, and give
    /// `Ok(0)`. One is a frame that the hub sent itself, because its
    /// subscribers had the message when it was published. The other is a
    /// frame that comes after the hub was closed.
    ///
    /// An error is a frame that the hub cannot read. A hub of other types
    /// wrote it, or no hub wrote it.
    ///
    /// ```
    /// # use std::sync::{Arc, Mutex};
    /// # use sokkel_live::{Hub, Inbox, Relay};
    /// # #[derive(Clone, Default)]
    /// # struct Held(Arc<Mutex<Option<Inbox>>>);
    /// # impl Relay for Held {
    /// # fn watch(&self, _: &str) {}
    /// # fn unwatch(&self, _: &str) {}
    /// #     fn send(&self, _: String) {}
    /// #     fn start(&self, inbox: Inbox) { *self.0.lock().unwrap() = Some(inbox); }
    /// # }
    /// # let held = Held::default();
    /// let hub: Hub<String, u32> = Hub::relayed(8, held.clone());
    /// let _sub = hub.subscribe(["n".to_owned()]);
    /// let inbox = held.0.lock().unwrap().take().unwrap();
    /// assert!(inbox.deliver(r#"{"origin":1,"topic":"n","message":"seven"}"#).is_err());
    /// ```
    pub fn deliver(&self, frame: &str) -> Result<usize, serde_json::Error> {
        self.hub.receive(frame)
    }

    /// Tells the hub that frames for it were lost (the relay's connection
    /// dropped and was made again), and says how many subscribers were
    /// told.
    ///
    /// Each subscriber misses a message, as one that fell behind does
    /// ([`RecvError::Missed`](crate::RecvError::Missed)). A connection
    /// served with the default
    /// [`Behind::Close`](crate::socket::Behind::Close) closes, so its
    /// client reconnects for what is current.
    ///
    /// Call it after the relay receives again. A client that reconnects
    /// before then could miss what is sent in the meantime, and nothing
    /// would show it.
    ///
    /// ```
    /// # use std::sync::{Arc, Mutex};
    /// # use sokkel_live::{Hub, Inbox, Relay, TryRecvError};
    /// # #[derive(Clone, Default)]
    /// # struct Held(Arc<Mutex<Option<Inbox>>>);
    /// # impl Relay for Held {
    /// # fn watch(&self, _: &str) {}
    /// # fn unwatch(&self, _: &str) {}
    /// #     fn send(&self, _: String) {}
    /// #     fn start(&self, inbox: Inbox) { *self.0.lock().unwrap() = Some(inbox); }
    /// # }
    /// # let held = Held::default();
    /// let hub: Hub<String, u32> = Hub::relayed(8, held.clone());
    /// let mut sub = hub.subscribe(["n".to_owned()]);
    /// hub.publish(&"n".to_owned(), 1);
    ///
    /// let inbox = held.0.lock().unwrap().take().unwrap();
    /// assert_eq!(inbox.lost(), 1);
    /// assert_eq!(sub.try_recv(), Err(TryRecvError::Missed(1)));
    /// // What was held is still there after the gap is reported.
    /// assert_eq!(sub.try_recv().unwrap().message, 1);
    /// ```
    pub fn lost(&self) -> usize {
        self.hub.lost()
    }

    /// Tells the hub that frames on `topics` (each topic as JSON) were
    /// lost, and says how many subscribers were told. These are the
    /// subscribers of any of the topics, each once, as with
    /// [`lost`](Inbox::lost). It ignores a topic that the hub cannot read,
    /// or that has no subscriber on the hub.
    ///
    /// ```
    /// # use std::sync::{Arc, Mutex};
    /// # use sokkel_live::{Hub, Inbox, Relay, TryRecvError};
    /// # #[derive(Clone, Default)]
    /// # struct Held(Arc<Mutex<Option<Inbox>>>);
    /// # impl Relay for Held {
    /// # fn watch(&self, _: &str) {}
    /// # fn unwatch(&self, _: &str) {}
    /// #     fn send(&self, _: String) {}
    /// #     fn start(&self, inbox: Inbox) { *self.0.lock().unwrap() = Some(inbox); }
    /// # }
    /// # let held = Held::default();
    /// let hub: Hub<String, u32> = Hub::relayed(8, held.clone());
    /// let mut news = hub.subscribe(["news".to_owned()]);
    /// let mut both = hub.subscribe(["news".to_owned(), "sport".to_owned()]);
    /// let mut sport = hub.subscribe(["sport".to_owned()]);
    ///
    /// let inbox = held.0.lock().unwrap().take().unwrap();
    /// assert_eq!(inbox.lost_on(&[r#""news""#, r#""weather""#]), 2);
    /// assert_eq!(news.try_recv(), Err(TryRecvError::Missed(1)));
    /// assert_eq!(both.try_recv(), Err(TryRecvError::Missed(1)));
    /// assert_eq!(sport.try_recv(), Err(TryRecvError::Empty));
    /// ```
    pub fn lost_on(&self, topics: &[&str]) -> usize {
        self.hub.lost_on(topics)
    }

    /// Whether the hub is closed, or gone. A task of the relay can then
    /// stop.
    ///
    /// ```
    /// # use std::sync::{Arc, Mutex};
    /// # use sokkel_live::{Hub, Inbox, Relay};
    /// # #[derive(Clone, Default)]
    /// # struct Held(Arc<Mutex<Option<Inbox>>>);
    /// # impl Relay for Held {
    /// # fn watch(&self, _: &str) {}
    /// # fn unwatch(&self, _: &str) {}
    /// #     fn send(&self, _: String) {}
    /// #     fn start(&self, inbox: Inbox) { *self.0.lock().unwrap() = Some(inbox); }
    /// # }
    /// # let held = Held::default();
    /// let hub: Hub<u8, u8> = Hub::relayed(8, held.clone());
    /// let inbox = held.0.lock().unwrap().take().unwrap();
    /// assert!(!inbox.is_closed());
    /// hub.close();
    /// assert!(inbox.is_closed());
    /// ```
    pub fn is_closed(&self) -> bool {
        self.hub.is_closed()
    }
}

impl fmt::Debug for Inbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Inbox")
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

/// A frame as a hub writes it: which hub sent it, and what was published.
#[derive(Serialize)]
pub(crate) struct FrameOut<'a, T, M> {
    pub origin: u64,
    pub topic: &'a T,
    pub message: &'a M,
}

/// A frame as a hub reads it.
#[derive(Deserialize)]
pub(crate) struct FrameIn<T, M> {
    pub origin: u64,
    pub topic: T,
    pub message: M,
}

/// A number for a hub that no other hub on the relay has: random, from the
/// standard library's per-process seed, the process id, the time and a
/// count of the hubs made here.
pub(crate) fn new_origin() -> u64 {
    static MADE: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.write_u64(MADE.fetch_add(1, Ordering::Relaxed));
    if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
        hasher.write_u128(now.as_nanos());
    }
    hasher.finish()
}
