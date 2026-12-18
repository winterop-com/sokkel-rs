//! The relay: what carries the messages a hub publishes to the hubs of the
//! other processes, and back.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Carries frames between the hubs of several processes, so a message
/// published on any of them reaches the subscribers on all of them.
///
/// A relay knows nothing of topics or messages: the hub writes each
/// message it publishes as a frame, a JSON text, and hands it to
/// [`send`](Relay::send); the relay brings every frame sent by any hub on
/// it, this one's own included, to each hub's [`Inbox`]. The hub reads the
/// frame back and publishes it to its own subscribers, unless it sent it
/// itself, since it delivered its own messages when they were published.
/// A local subscriber therefore receives each message once, whether or not
/// the relay echoes it.
///
/// [`postgres::PgRelay`](crate::postgres::PgRelay) (the `postgres`
/// feature) is a relay on Postgres `LISTEN`/`NOTIFY`. Another transport (a
/// message broker, Redis's publish and subscribe) implements the two
/// methods, and the hub is unchanged.
///
/// A relay may send only what another process watches: the hub tells it
/// which topics it holds ([`watch`](Relay::watch) and
/// [`unwatch`](Relay::unwatch)) and hands it each frame with its topic
/// ([`send_on`](Relay::send_on)). One that ignores them sends everything,
/// which is correct and costs more.
///
/// A relay that knows it missed frames meant for its hub (a connection
/// that dropped and was made again) says so with [`Inbox::lost`], or with
/// [`Inbox::lost_on`] when it knows their topics: those subscribers then
/// miss a message ([`RecvError::Missed`](crate::RecvError::Missed)), and a
/// connection served with [`Behind::Close`](crate::socket::Behind::Close),
/// the default, closes, so its client reconnects for what is current. A
/// relay whose own frames were lost (a queue that was full, a database
/// that did not answer) tells the others, as the relay on Postgres does,
/// or at least logs it; a client that must not miss anything also asks
/// for what is current from time to time.
///
/// A relay in one process, delivering at once, connects hubs as several
/// servers would be:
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
    /// Send `frame` to the hubs on every process on the relay, the sender's
    /// own included or not (a hub ignores its own frames). Called by
    /// [`Hub::publish`](crate::Hub::publish), so it must not wait: queue the
    /// frame for a task of the relay's own, and drop it (and report that)
    /// rather than block when the queue is full.
    ///
    /// Each frame is a JSON object written by the hub; a relay carries it as
    /// it is. The relay on Postgres, for one:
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

    /// Send `frame`, a message published on `topic` (the topic as JSON), as
    /// [`send`](Relay::send) does. The hub calls this one; a relay that sends
    /// only what another process watches reads the topic here. By default
    /// it sends the frame whatever its topic, which is never wrong, only
    /// more than needed: a relay that wraps another passes this on too.
    fn send_on(&self, topic: &str, frame: String) {
        let _ = topic;
        self.send(frame);
    }

    /// The hub has its first subscriber to `topic` (the topic as JSON): a
    /// relay that sends only what is watched tells the other processes, so
    /// they send this one its messages. Called in order with
    /// [`unwatch`](Relay::unwatch) for each topic, so it must not wait.
    ///
    /// No default: a relay that wraps another (to hold frames while it
    /// connects, say) must pass this on, or the processes that send only
    /// what is watched would send its hub nothing. One that carries every
    /// frame everywhere does nothing here.
    fn watch(&self, topic: &str);

    /// The hub's last subscriber to `topic` (the topic as JSON) has gone.
    /// Passed on as [`watch`](Relay::watch) is.
    fn unwatch(&self, topic: &str);

    /// Bring every frame sent on the relay from now on, by any process, to
    /// `inbox`, until the relay is dropped. Called once, by the hub the
    /// relay is given to ([`Hub::relayed`](crate::Hub::relayed)), before
    /// anything is sent; a relay that runs a task to receive starts it here.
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

/// Where a [`Relay`] brings the frames it receives: the hub it was given
/// to. Holding an inbox does not keep the hub open.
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

    /// Publish what `frame` carries to the hub's subscribers, and say how
    /// many there were, as [`Hub::publish`](crate::Hub::publish) does. A
    /// frame the hub sent itself is delivered to no one (its subscribers
    /// had the message when it was published), nor is one that comes after
    /// the hub was closed: both give `Ok(0)`. An error is a frame that is
    /// not one the hub can read: written by a hub of other types, or not by
    /// a hub at all.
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

    /// Tell the hub that frames meant for it were lost (the relay's
    /// connection dropped and was made again), and say how many
    /// subscribers were told. Each misses a message, as one that fell
    /// behind does ([`RecvError::Missed`](crate::RecvError::Missed)), and a
    /// connection served with the default
    /// [`Behind::Close`](crate::socket::Behind::Close) closes, so its client
    /// reconnects for what is current.
    ///
    /// Call it once the relay receives again: a client that reconnects
    /// before then could miss what is sent meanwhile, unseen.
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

    /// Tell the hub that frames on `topics` (each topic as JSON) were lost,
    /// and say how many subscribers were told: those of any of the topics,
    /// each once, as with [`lost`](Inbox::lost). A topic the hub cannot
    /// read, or holds no subscriber to, is passed over.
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

    /// Whether the hub is closed, or gone: a relay's task may then stop.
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
