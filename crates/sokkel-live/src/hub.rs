//! The hub: topics, subscribers, and the fan-out between them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::Notify;

use crate::relay::{FrameIn, FrameOut, Inbox, Receive, Relay, new_origin};

/// How many messages the buffer of a subscriber holds when
/// [`Hub::default`] makes the hub.
pub const DEFAULT_CAPACITY: usize = 64;

/// What a topic must be: a key that the hub can keep in a map and give to
/// each subscriber. Every type that is `Eq + Hash + Clone` and can cross
/// threads implements it. Examples are `String`, `u64`, a UUID or an enum
/// of the application's own.
pub trait Topic: Eq + Hash + Clone + Send + Sync + 'static {}

impl<T: Eq + Hash + Clone + Send + Sync + 'static> Topic for T {}

/// A message as a subscriber receives it: the topic that it was published
/// on, its number on that topic, and the message.
///
/// ```
/// use sokkel_live::Hub;
///
/// let hub = Hub::<&str, String>::new(8);
/// let mut sub = hub.subscribe(["prices"]);
/// hub.publish(&"prices", "up".to_owned());
/// let delivery = sub.try_recv().unwrap();
/// assert_eq!((delivery.topic, delivery.seq, delivery.message.as_str()), ("prices", 1, "up"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery<T, M> {
    /// The topic the message was published on.
    pub topic: T,
    /// The message's number on its topic. It is one more than the number
    /// of the message published on the topic before it. It starts at 1
    /// when the topic gets its first subscriber.
    ///
    /// Every subscriber of the topic on this hub sees the same number for
    /// the same message, so a gap means that messages were missed. Each
    /// hub numbers what it delivers. Thus a [relayed](Hub::relayed)
    /// message can have another number on the hub of another process.
    pub seq: u64,
    /// The message.
    pub message: M,
}

/// Why [`Subscription::recv`] gave no message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecvError {
    /// The subscriber fell behind. Its buffer was full, and this many of
    /// the oldest messages were dropped to make room. The next call
    /// receives the oldest message still held.
    ///
    /// If a relay lost messages ([`Inbox::lost`](crate::Inbox::lost)),
    /// every subscriber counts one more. The relay cannot say how many
    /// there were or for whom.
    Missed(u64),
    /// The hub was closed (by [`Hub::close`] or by dropping every handle to
    /// it) and every message held for this subscriber has been received.
    Closed,
}

impl fmt::Display for RecvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecvError::Missed(n) => write!(f, "fell behind and missed {n} messages"),
            RecvError::Closed => f.write_str("the hub is closed"),
        }
    }
}

impl std::error::Error for RecvError {}

/// Why [`Subscription::try_recv`] gave no message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TryRecvError {
    /// Nothing is waiting now.
    Empty,
    /// As [`RecvError::Missed`].
    Missed(u64),
    /// As [`RecvError::Closed`].
    Closed,
}

impl fmt::Display for TryRecvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TryRecvError::Empty => f.write_str("no message is waiting"),
            TryRecvError::Missed(n) => write!(f, "fell behind and missed {n} messages"),
            TryRecvError::Closed => f.write_str("the hub is closed"),
        }
    }
}

impl std::error::Error for TryRecvError {}

/// Sends messages from publishers to the subscribers of each topic.
///
/// A hub is a handle. It is cheap to clone, and every clone is the same
/// hub.
///
/// A publisher never waits. Each subscriber has a buffer of a fixed size
/// (its [capacity](Hub::capacity)). A subscriber whose buffer is full
/// loses its oldest message to make room for the new one. Its next
/// [`recv`](Subscription::recv) says how many it lost. Thus a slow client
/// does not delay the request that published, or the other clients. The
/// server never holds more than `capacity` messages for it.
///
/// ```
/// use sokkel_live::{Hub, RecvError};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let hub = Hub::<String, u32>::new(2);
/// let mut slow = hub.subscribe(["ticks".to_owned()]);
/// for n in 1..=5 {
///     hub.publish(&"ticks".to_owned(), n);
/// }
/// // Three were dropped to keep the buffer at two; the last two remain.
/// assert_eq!(slow.recv().await, Err(RecvError::Missed(3)));
/// assert_eq!(slow.recv().await.unwrap().message, 4);
/// assert_eq!(slow.recv().await.unwrap().message, 5);
/// # });
/// ```
pub struct Hub<T, M> {
    shared: Arc<Shared<T, M>>,
}

struct Shared<T, M> {
    state: Mutex<State<T, M>>,
    capacity: usize,
    closed: AtomicBool,
    /// Wakes [`Hub::drained`] when the last subscription ends.
    empty: Notify,
    /// The [`Hub`] handles alive; the hub closes when the last is dropped.
    handles: AtomicUsize,
    /// With a relay: sends each message published here to the hubs of the
    /// other processes.
    outbound: Option<Outbound<T, M>>,
    /// With a relay: tells it of a topic's first subscriber here (`true`)
    /// and its last one gone (`false`). Called under the state lock, so in
    /// order for each topic.
    watcher: Option<Watcher<T>>,
}

/// Writes a message published here as a frame and hands it to the relay.
type Outbound<T, M> = Box<dyn Fn(&T, &M) + Send + Sync>;

/// Tells the relay that a topic is watched here, or no longer.
type Watcher<T> = Box<dyn Fn(&T, bool) + Send + Sync>;

struct State<T, M> {
    topics: HashMap<T, TopicState>,
    queues: HashMap<u64, Arc<Queue<T, M>>>,
    next_id: u64,
}

struct TopicState {
    seq: u64,
    members: Vec<u64>,
}

struct Queue<T, M> {
    buffer: Mutex<Buffer<T, M>>,
    notify: Notify,
}

struct Buffer<T, M> {
    held: VecDeque<Delivery<T, M>>,
    missed: u64,
}

fn lock<X>(m: &Mutex<X>) -> MutexGuard<'_, X> {
    // A panic while a lock was held leaves plain data behind, still usable.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<T: Topic, M: Clone + Send + 'static> Hub<T, M> {
    /// A hub whose subscribers each hold up to `capacity` messages (at
    /// least one).
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<u64, String>::new(128);
    /// assert_eq!(hub.capacity(), 128);
    /// ```
    pub fn new(capacity: usize) -> Self {
        Hub {
            shared: Arc::new(Shared::new(capacity, None, None)),
        }
    }

    /// How many messages each subscriber's buffer holds.
    ///
    /// ```
    /// assert_eq!(sokkel_live::Hub::<u64, u64>::default().capacity(), sokkel_live::DEFAULT_CAPACITY);
    /// ```
    pub fn capacity(&self) -> usize {
        self.shared.capacity
    }

    /// A subscriber to `topics`. It receives what is published on any of
    /// them from now on, in the order of publication. It can
    /// [join](Subscription::join) more topics later. When the subscription
    /// is dropped, it unsubscribes.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let sub = hub.subscribe(["a", "b"]);
    /// assert_eq!(hub.subscribers(&"a"), 1);
    /// drop(sub);
    /// assert_eq!(hub.subscribers(&"a"), 0);
    /// ```
    pub fn subscribe(&self, topics: impl IntoIterator<Item = T>) -> Subscription<T, M> {
        let queue = Arc::new(Queue {
            buffer: Mutex::new(Buffer {
                held: VecDeque::new(),
                missed: 0,
            }),
            notify: Notify::new(),
        });
        let id = {
            let mut state = lock(&self.shared.state);
            let id = state.next_id;
            state.next_id += 1;
            state.queues.insert(id, queue.clone());
            id
        };
        let mut sub = Subscription {
            shared: self.shared.clone(),
            queue,
            id,
            topics: HashSet::new(),
        };
        for topic in topics {
            sub.join(topic);
        }
        sub
    }

    /// Sends `message` to every subscriber of `topic`, and says how many
    /// there were. If there are none, the message goes nowhere and the
    /// numbers of the topic do not change. It never waits: a full buffer
    /// drops its oldest message instead.
    ///
    /// A [relayed](Hub::relayed) hub also gives the message to its relay,
    /// whatever its own subscribers. The hubs of the other processes
    /// deliver it to theirs. The count is of this hub's subscribers alone.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// assert_eq!(hub.publish(&"nobody", 1), 0);
    /// let _a = hub.subscribe(["room"]);
    /// let _b = hub.subscribe(["room"]);
    /// assert_eq!(hub.publish(&"room", 2), 2);
    /// ```
    pub fn publish(&self, topic: &T, message: M) -> usize {
        if let Some(outbound) = &self.shared.outbound {
            // A closed hub relays nothing either.
            if self.is_closed() {
                return 0;
            }
            outbound(topic, &message);
        }
        self.shared.deliver(topic, message)
    }

    /// How many subscribers `topic` has now.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let _sub = hub.subscribe(["room"]);
    /// assert_eq!((hub.subscribers(&"room"), hub.subscribers(&"hall")), (1, 0));
    /// ```
    pub fn subscribers(&self, topic: &T) -> usize {
        lock(&self.shared.state)
            .topics
            .get(topic)
            .map_or(0, |t| t.members.len())
    }

    /// How many topics have at least one subscriber.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let _sub = hub.subscribe(["a", "b"]);
    /// assert_eq!(hub.topics(), 2);
    /// ```
    pub fn topics(&self) -> usize {
        lock(&self.shared.state).topics.len()
    }

    /// How many subscriptions are open, on any topics or none.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let _a = hub.subscribe(["a"]);
    /// let _b = hub.subscribe([]);
    /// assert_eq!(hub.subscriptions(), 2);
    /// ```
    pub fn subscriptions(&self) -> usize {
        lock(&self.shared.state).queues.len()
    }

    /// Closes the hub, for a server that shuts down. From now on, a
    /// publication does nothing. Each subscriber receives what it holds,
    /// then [`RecvError::Closed`]. The drop of the last handle to a hub
    /// also closes it.
    ///
    /// ```
    /// use sokkel_live::{Hub, RecvError};
    ///
    /// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
    /// let hub = Hub::<&str, u32>::new(8);
    /// let mut sub = hub.subscribe(["a"]);
    /// hub.publish(&"a", 1);
    /// hub.close();
    /// assert_eq!(hub.publish(&"a", 2), 0);
    /// assert_eq!(sub.recv().await.unwrap().message, 1);
    /// assert_eq!(sub.recv().await, Err(RecvError::Closed));
    /// # });
    /// ```
    pub fn close(&self) {
        self.shared.close();
    }

    /// Waits until no subscription is left. A server that shuts down calls
    /// it after [`close`](Hub::close) and before it exits.
    ///
    /// A web server does not wait for its WebSockets when it stops. Without
    /// this wait, the program can end before a socket has sent its close
    /// frame. Give the wait a time limit, because a subscriber can be slow.
    ///
    /// It counts every subscription of this hub, not only those of sockets.
    /// If the program also subscribes for itself, end those subscriptions
    /// first. If not, the wait does not end before the time limit.
    ///
    /// ```
    /// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let sub = hub.subscribe(["a"]);
    /// hub.close();
    /// drop(sub);
    /// hub.drained().await;
    /// assert_eq!(hub.subscriptions(), 0);
    /// # });
    /// ```
    pub async fn drained(&self) {
        loop {
            let mut empty = std::pin::pin!(self.shared.empty.notified());
            // Listens before the check, so no end between the two is lost.
            empty.as_mut().enable();
            if self.subscriptions() == 0 {
                return;
            }
            empty.await;
        }
    }

    /// Whether the hub is closed.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<u8, u8>::new(1);
    /// assert!(!hub.is_closed());
    /// hub.close();
    /// assert!(hub.is_closed());
    /// ```
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }
}

impl<T: Topic, M: Clone + Send + 'static> Hub<T, M>
where
    T: Serialize + DeserializeOwned,
    M: Serialize + DeserializeOwned,
{
    /// A hub whose subscribers each hold up to `capacity` messages.
    /// `relay` joins it to the hubs of the other processes. What is
    /// published on any of them reaches the subscribers of every one, each
    /// subscriber once. The topic and the message go between processes as
    /// JSON. Thus this needs `Serialize` and `Deserialize`, and
    /// [`Hub::new`] does not.
    ///
    /// Each hub numbers what it delivers ([`Delivery::seq`]), so the same
    /// message can have different numbers on two processes. A client that
    /// reconnects to another process starts again from what is current, as
    /// after any reconnect.
    ///
    /// A message that cannot be written as JSON (such as a map whose keys
    /// are not strings) is delivered here only. See [`Relay`] and [More
    /// than one server](crate#more-than-one-server).
    ///
    /// ```
    /// # use std::sync::{Arc, Mutex};
    /// # use sokkel_live::{Inbox, Relay};
    /// # #[derive(Clone, Default)]
    /// # struct Wire(Arc<Mutex<Vec<Inbox>>>);
    /// # impl Relay for Wire {
    /// # fn watch(&self, _: &str) {}
    /// # fn unwatch(&self, _: &str) {}
    /// #     fn send(&self, frame: String) {
    /// #         for inbox in self.0.lock().unwrap().iter() { let _ = inbox.deliver(&frame); }
    /// #     }
    /// #     fn start(&self, inbox: Inbox) { self.0.lock().unwrap().push(inbox); }
    /// # }
    /// use sokkel_live::Hub;
    ///
    /// // `Wire` relays between hubs in this process; see `Relay`.
    /// let wire = Wire::default();
    /// let a: Hub<u32, String> = Hub::relayed(64, wire.clone());
    /// let b: Hub<u32, String> = Hub::relayed(64, wire);
    /// let mut on_b = b.subscribe([7]);
    ///
    /// // No subscriber on `a`, one on `b`.
    /// assert_eq!(a.publish(&7, "moved".to_owned()), 0);
    /// assert_eq!(on_b.try_recv().unwrap().message, "moved");
    /// ```
    pub fn relayed(capacity: usize, relay: impl Relay) -> Self {
        let origin = new_origin();
        let relay = Arc::new(relay);
        let sender = relay.clone();
        let outbound: Outbound<T, M> = Box::new(move |topic, message| {
            let frame = FrameOut {
                origin,
                topic,
                message,
            };
            if let (Ok(key), Ok(frame)) =
                (serde_json::to_string(topic), serde_json::to_string(&frame))
            {
                sender.send_on(&key, frame);
            }
        });
        let told = relay.clone();
        let watcher: Watcher<T> = Box::new(move |topic, watched| {
            if let Ok(key) = serde_json::to_string(topic) {
                if watched {
                    told.watch(&key);
                } else {
                    told.unwatch(&key);
                }
            }
        });
        let shared = Arc::new(Shared::new(capacity, Some(outbound), Some(watcher)));
        relay.start(Inbox::new(Arriving {
            shared: Arc::downgrade(&shared),
            origin,
        }));
        Hub { shared }
    }
}

/// What a relay brings to a hub: frames from the hubs of other processes,
/// to publish here.
struct Arriving<T, M> {
    shared: Weak<Shared<T, M>>,
    origin: u64,
}

impl<T, M> Receive for Arriving<T, M>
where
    T: Topic + DeserializeOwned,
    M: Clone + Send + DeserializeOwned + 'static,
{
    fn receive(&self, frame: &str) -> Result<usize, serde_json::Error> {
        let frame: FrameIn<T, M> = serde_json::from_str(frame)?;
        if frame.origin == self.origin {
            // Delivered here when it was published.
            return Ok(0);
        }
        Ok(self
            .shared
            .upgrade()
            .map_or(0, |shared| shared.deliver(&frame.topic, frame.message)))
    }

    fn lost(&self) -> usize {
        self.shared.upgrade().map_or(0, |shared| shared.lost())
    }

    fn lost_on(&self, topics: &[&str]) -> usize {
        let topics: Vec<T> = topics
            .iter()
            .filter_map(|t| serde_json::from_str(t).ok())
            .collect();
        self.shared
            .upgrade()
            .map_or(0, |shared| shared.lost_on(&topics))
    }

    fn is_closed(&self) -> bool {
        self.shared
            .upgrade()
            .is_none_or(|shared| shared.closed.load(Ordering::Acquire))
    }
}

impl<T: Topic, M: Clone + Send + 'static> Shared<T, M> {
    fn new(capacity: usize, outbound: Option<Outbound<T, M>>, watcher: Option<Watcher<T>>) -> Self {
        Shared {
            state: Mutex::new(State {
                topics: HashMap::new(),
                queues: HashMap::new(),
                next_id: 0,
            }),
            capacity: capacity.max(1),
            closed: AtomicBool::new(false),
            empty: Notify::new(),
            handles: AtomicUsize::new(1),
            outbound,
            watcher,
        }
    }

    /// Deliver `message` to the subscribers of `topic` here.
    fn deliver(&self, topic: &T, message: M) -> usize {
        let mut state = lock(&self.state);
        // Checked under the lock that closing takes, so no message lands
        // after a subscriber has been told the hub is closed.
        if self.closed.load(Ordering::Acquire) {
            return 0;
        }
        let State { topics, queues, .. } = &mut *state;
        let Some(entry) = topics.get_mut(topic) else {
            return 0;
        };
        entry.seq += 1;
        let seq = entry.seq;
        let mut reached = 0;
        for id in &entry.members {
            if let Some(queue) = queues.get(id) {
                queue.push(
                    Delivery {
                        topic: topic.clone(),
                        seq,
                        message: message.clone(),
                    },
                    self.capacity,
                );
                reached += 1;
            }
        }
        reached
    }
}

impl<T, M> Shared<T, M> {
    /// Count a message missed on every subscription here, as if each had
    /// fallen behind: the relay lost messages, and any of them may have
    /// been for any subscriber.
    fn lost(&self) -> usize {
        let queues: Vec<_> = {
            let state = lock(&self.state);
            if self.closed.load(Ordering::Acquire) {
                return 0;
            }
            state.queues.values().cloned().collect()
        };
        for queue in &queues {
            lock(&queue.buffer).missed += 1;
            queue.notify.notify_one();
        }
        queues.len()
    }

    fn close(&self) {
        let queues: Vec<_> = {
            // Under the state lock: a publication either finished before
            // this, or sees the hub closed.
            let state = lock(&self.state);
            self.closed.store(true, Ordering::Release);
            state.queues.values().cloned().collect()
        };
        for queue in queues {
            queue.notify.notify_one();
        }
    }
}

impl<T: Topic, M> Shared<T, M> {
    /// Tell the relay, if there is one, that `topic` is watched here or no
    /// longer. Called under the state lock.
    fn watched(&self, topic: &T, watched: bool) {
        if let Some(watcher) = &self.watcher {
            watcher(topic, watched);
        }
    }

    /// Count a message missed on each subscription to any of `topics`, once
    /// however many of them it holds.
    fn lost_on(&self, topics: &[T]) -> usize {
        let queues: Vec<_> = {
            let state = lock(&self.state);
            if self.closed.load(Ordering::Acquire) {
                return 0;
            }
            let ids: HashSet<u64> = topics
                .iter()
                .filter_map(|t| state.topics.get(t))
                .flat_map(|entry| entry.members.iter().copied())
                .collect();
            ids.iter()
                .filter_map(|id| state.queues.get(id).cloned())
                .collect()
        };
        for queue in &queues {
            lock(&queue.buffer).missed += 1;
            queue.notify.notify_one();
        }
        queues.len()
    }
}

impl<T: Topic, M: Clone + Send + 'static> Default for Hub<T, M> {
    /// A hub with [`DEFAULT_CAPACITY`].
    fn default() -> Self {
        Hub::new(DEFAULT_CAPACITY)
    }
}

impl<T, M> Clone for Hub<T, M> {
    fn clone(&self) -> Self {
        self.shared.handles.fetch_add(1, Ordering::Relaxed);
        Hub {
            shared: self.shared.clone(),
        }
    }
}

impl<T, M> Drop for Hub<T, M> {
    fn drop(&mut self) {
        if self.shared.handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.shared.close();
        }
    }
}

impl<T, M> fmt::Debug for Hub<T, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.shared.state);
        f.debug_struct("Hub")
            .field("capacity", &self.shared.capacity)
            .field("topics", &state.topics.len())
            .field("subscriptions", &state.queues.len())
            .field("closed", &self.shared.closed.load(Ordering::Relaxed))
            .field("relayed", &self.shared.outbound.is_some())
            .finish()
    }
}

impl<T, M> Queue<T, M> {
    fn push(&self, delivery: Delivery<T, M>, capacity: usize) {
        {
            let mut buffer = lock(&self.buffer);
            if buffer.held.len() >= capacity {
                buffer.held.pop_front();
                buffer.missed += 1;
            }
            buffer.held.push_back(delivery);
        }
        self.notify.notify_one();
    }
}

/// One subscriber: the messages published on its topics, in order. A
/// buffer of the hub's [capacity](Hub::capacity) holds them until they are
/// received.
///
/// [`Hub::subscribe`] makes it. When it is dropped, it unsubscribes from
/// every topic.
///
/// ```
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let hub = sokkel_live::Hub::<&str, &str>::new(8);
/// let mut sub = hub.subscribe(["lobby"]);
/// sub.join("kitchen");
/// hub.publish(&"kitchen", "the soup is ready");
/// hub.publish(&"lobby", "a guest arrived");
/// assert_eq!(sub.recv().await.unwrap().topic, "kitchen");
/// assert_eq!(sub.recv().await.unwrap().topic, "lobby");
/// # });
/// ```
pub struct Subscription<T: Topic, M> {
    shared: Arc<Shared<T, M>>,
    queue: Arc<Queue<T, M>>,
    id: u64,
    topics: HashSet<T>,
}

impl<T: Topic, M> Subscription<T, M> {
    /// The next message. It waits for one if none is held. Messages come
    /// in the order of publication, across all the topics of the
    /// subscription.
    ///
    /// After the subscriber falls behind, the first call says how many
    /// were missed ([`RecvError::Missed`]). The next call continues with
    /// the oldest message still held. It is safe to cancel, as in a
    /// `select!`: nothing is lost.
    ///
    /// ```
    /// # tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let mut sub = hub.subscribe(["n"]);
    /// let publisher = hub.clone();
    /// tokio::spawn(async move { publisher.publish(&"n", 7) });
    /// assert_eq!(sub.recv().await.unwrap().message, 7);
    /// # });
    /// ```
    pub async fn recv(&mut self) -> Result<Delivery<T, M>, RecvError> {
        loop {
            match self.try_recv() {
                Ok(d) => return Ok(d),
                Err(TryRecvError::Missed(n)) => return Err(RecvError::Missed(n)),
                Err(TryRecvError::Closed) => return Err(RecvError::Closed),
                Err(TryRecvError::Empty) => self.queue.notify.notified().await,
            }
        }
    }

    /// The next message if one is held. It does not wait.
    ///
    /// ```
    /// use sokkel_live::TryRecvError;
    ///
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let mut sub = hub.subscribe(["n"]);
    /// assert_eq!(sub.try_recv(), Err(TryRecvError::Empty));
    /// hub.publish(&"n", 1);
    /// assert_eq!(sub.try_recv().unwrap().message, 1);
    /// ```
    pub fn try_recv(&mut self) -> Result<Delivery<T, M>, TryRecvError> {
        // Read before the buffer: once the hub is seen closed, every
        // message published before it is already held, so an empty buffer
        // then means the end.
        let closed = self.shared.closed.load(Ordering::Acquire);
        let mut buffer = lock(&self.queue.buffer);
        if buffer.missed > 0 {
            let n = std::mem::take(&mut buffer.missed);
            return Err(TryRecvError::Missed(n));
        }
        if let Some(d) = buffer.held.pop_front() {
            return Ok(d);
        }
        if closed {
            Err(TryRecvError::Closed)
        } else {
            Err(TryRecvError::Empty)
        }
    }

    /// Also receives what is published on `topic` from now on. False if it
    /// is already subscribed to it.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let mut sub = hub.subscribe([]);
    /// assert!(sub.join("news"));
    /// assert!(!sub.join("news"));
    /// assert_eq!(hub.subscribers(&"news"), 1);
    /// ```
    pub fn join(&mut self, topic: T) -> bool {
        if !self.topics.insert(topic.clone()) {
            return false;
        }
        let mut state = lock(&self.shared.state);
        let entry = state.topics.entry(topic).or_insert_with_key(|topic| {
            self.shared.watched(topic, true);
            TopicState {
                seq: 0,
                members: Vec::new(),
            }
        });
        entry.members.push(self.id);
        true
    }

    /// Stops receiving what is published on `topic`. Messages of it that
    /// are already held are still received. False if it is not subscribed
    /// to it.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let mut sub = hub.subscribe(["news"]);
    /// assert!(sub.leave(&"news"));
    /// assert_eq!(hub.subscribers(&"news"), 0);
    /// ```
    pub fn leave(&mut self, topic: &T) -> bool {
        if !self.topics.remove(topic) {
            return false;
        }
        let mut state = lock(&self.shared.state);
        if remove_member(&mut state, topic, self.id) {
            self.shared.watched(topic, false);
        }
        true
    }

    /// The topics that it is subscribed to, in no particular order.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// let sub = hub.subscribe(["a"]);
    /// assert_eq!(sub.topics().collect::<Vec<_>>(), [&"a"]);
    /// ```
    pub fn topics(&self) -> impl Iterator<Item = &T> {
        self.topics.iter()
    }
}

/// Take `id` off `topic`; whether that was the topic's last subscriber.
fn remove_member<T: Topic, M>(state: &mut State<T, M>, topic: &T, id: u64) -> bool {
    if let Some(entry) = state.topics.get_mut(topic) {
        entry.members.retain(|m| *m != id);
        if entry.members.is_empty() {
            state.topics.remove(topic);
            return true;
        }
    }
    false
}

impl<T: Topic, M> Drop for Subscription<T, M> {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        for topic in &self.topics {
            if remove_member(&mut state, topic, self.id) {
                self.shared.watched(topic, false);
            }
        }
        state.queues.remove(&self.id);
        if state.queues.is_empty() {
            self.shared.empty.notify_waiters();
        }
    }
}

impl<T: Topic + fmt::Debug, M> fmt::Debug for Subscription<T, M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subscription")
            .field("topics", &self.topics)
            .field("held", &lock(&self.queue.buffer).held.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn fans_out_to_every_subscriber_of_a_topic_only() {
        let hub = Hub::<&str, u32>::new(8);
        let mut a = hub.subscribe(["x"]);
        let mut b = hub.subscribe(["x", "y"]);
        let mut c = hub.subscribe(["y"]);
        assert_eq!(hub.publish(&"x", 1), 2);
        assert_eq!(hub.publish(&"y", 2), 2);
        assert_eq!(a.recv().await.unwrap().message, 1);
        assert_eq!(a.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(b.recv().await.unwrap().message, 1);
        assert_eq!(b.recv().await.unwrap().message, 2);
        assert_eq!(c.recv().await.unwrap().message, 2);
    }

    #[tokio::test]
    async fn numbers_each_topic_on_its_own() {
        let hub = Hub::<&str, ()>::new(8);
        let mut early = hub.subscribe(["x", "y"]);
        hub.publish(&"x", ());
        let mut late = hub.subscribe(["x"]);
        hub.publish(&"x", ());
        hub.publish(&"y", ());
        let seqs: Vec<_> = (0..3)
            .map(|_| {
                let d = early.try_recv().unwrap();
                (d.topic, d.seq)
            })
            .collect();
        assert_eq!(seqs, [("x", 1), ("x", 2), ("y", 1)]);
        // The late subscriber sees the same number for the same message.
        assert_eq!(late.try_recv().unwrap().seq, 2);
    }

    #[tokio::test]
    async fn a_slow_subscriber_loses_its_oldest_and_hears_how_many() {
        let hub = Hub::<&str, u32>::new(3);
        let mut slow = hub.subscribe(["t"]);
        let mut fast = hub.subscribe(["t"]);
        for n in 1..=10 {
            hub.publish(&"t", n);
            // The fast one keeps up.
            assert_eq!(fast.try_recv().unwrap().message, n);
        }
        assert_eq!(slow.recv().await, Err(RecvError::Missed(7)));
        let rest: Vec<_> = (0..3).map(|_| slow.try_recv().unwrap()).collect();
        assert_eq!(
            rest.iter().map(|d| (d.seq, d.message)).collect::<Vec<_>>(),
            [(8, 8), (9, 9), (10, 10)]
        );
        assert_eq!(slow.try_recv(), Err(TryRecvError::Empty));
        // Caught up, it misses nothing more.
        hub.publish(&"t", 11);
        assert_eq!(slow.try_recv().unwrap().message, 11);
    }

    #[tokio::test]
    async fn publishing_never_waits_for_a_subscriber_that_reads_nothing() {
        let hub = Hub::<u8, Vec<u8>>::new(4);
        let _never_reads = hub.subscribe([1]);
        for _ in 0..10_000 {
            hub.publish(&1, vec![0; 16]);
        }
        let held = lock(&hub.shared.state).queues.values().next().map(|q| {
            let b = lock(&q.buffer);
            (b.held.len(), b.missed)
        });
        assert_eq!(held, Some((4, 9_996)));
    }

    #[tokio::test]
    async fn recv_wakes_when_a_message_comes() {
        let hub = Hub::<&str, u32>::new(8);
        let mut sub = hub.subscribe(["t"]);
        let publisher = hub.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            publisher.publish(&"t", 5);
        });
        let got = tokio::time::timeout(Duration::from_secs(2), sub.recv()).await;
        assert_eq!(got.unwrap().unwrap().message, 5);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn a_cancelled_recv_loses_nothing() {
        let hub = Hub::<&str, u32>::new(8);
        let mut sub = hub.subscribe(["t"]);
        // Wait, give up, then publish: the message is still there.
        let gave_up = tokio::time::timeout(Duration::from_millis(10), sub.recv()).await;
        assert!(gave_up.is_err());
        hub.publish(&"t", 1);
        hub.publish(&"t", 2);
        assert_eq!(sub.recv().await.unwrap().message, 1);
        assert_eq!(sub.recv().await.unwrap().message, 2);
    }

    #[tokio::test]
    async fn dropping_unsubscribes_and_forgets_empty_topics() {
        let hub = Hub::<&str, u32>::new(8);
        let a = hub.subscribe(["t", "u"]);
        let mut b = hub.subscribe(["t"]);
        assert_eq!((hub.topics(), hub.subscriptions()), (2, 2));
        drop(a);
        assert_eq!((hub.topics(), hub.subscriptions()), (1, 1));
        assert_eq!(hub.publish(&"u", 1), 0);
        b.leave(&"t");
        assert_eq!(hub.topics(), 0);
        // A topic made again starts its numbering again.
        b.join("t");
        hub.publish(&"t", 1);
        assert_eq!(b.try_recv().unwrap().seq, 1);
    }

    #[tokio::test]
    async fn the_last_handle_dropped_closes_the_hub() {
        let hub = Hub::<&str, u32>::new(8);
        let mut sub = hub.subscribe(["t"]);
        let other = hub.clone();
        drop(hub);
        other.publish(&"t", 1);
        drop(other);
        assert_eq!(sub.recv().await.unwrap().message, 1);
        assert_eq!(sub.recv().await, Err(RecvError::Closed));
    }

    #[tokio::test]
    async fn drained_waits_for_the_last_subscription() {
        let hub = Hub::<&str, u32>::new(8);
        // Nothing to wait for.
        hub.drained().await;
        let (first, last) = (hub.subscribe(["a"]), hub.subscribe([]));
        hub.close();
        drop(first);
        let short = Duration::from_millis(20);
        let early = tokio::time::timeout(short, hub.drained()).await;
        assert!(early.is_err(), "one subscription is left");
        tokio::spawn(async move {
            tokio::time::sleep(short).await;
            drop(last);
        });
        let end = tokio::time::timeout(Duration::from_secs(2), hub.drained()).await;
        assert!(end.is_ok(), "the last end wakes the wait");
    }

    #[tokio::test]
    async fn closing_wakes_a_waiting_subscriber_without_topics() {
        let hub = Hub::<&str, u32>::new(8);
        let mut sub = hub.subscribe([]);
        let closer = hub.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            closer.close();
        });
        let got = tokio::time::timeout(Duration::from_secs(2), sub.recv()).await;
        assert_eq!(got.unwrap(), Err(RecvError::Closed));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn closed_is_the_end_even_while_publishers_race_the_close() {
        for _ in 0..200 {
            let hub = Hub::<u8, u32>::new(100_000);
            let mut sub = hub.subscribe([0]);
            let publishers: Vec<_> = (0..3)
                .map(|_| {
                    let hub = hub.clone();
                    std::thread::spawn(move || (0..500).map(|n| hub.publish(&0, n)).sum::<usize>())
                })
                .collect();
            hub.close();
            let mut received = 0;
            while sub.recv().await.is_ok() {
                received += 1;
            }
            let published: usize = publishers.into_iter().map(|p| p.join().unwrap()).sum();
            // Every message a publisher delivered was received before Closed.
            assert_eq!(received, published);
            assert_eq!(sub.try_recv(), Err(TryRecvError::Closed));
        }
    }

    /// Every hub on the wire hears every frame, at once; frames are kept.
    #[derive(Clone, Default)]
    struct Wire {
        inboxes: Arc<Mutex<Vec<Inbox>>>,
        sent: Arc<Mutex<Vec<String>>>,
    }

    impl Relay for Wire {
        fn watch(&self, _: &str) {}
        fn unwatch(&self, _: &str) {}
        fn send(&self, frame: String) {
            for inbox in lock(&self.inboxes).iter() {
                inbox.deliver(&frame).unwrap();
            }
            lock(&self.sent).push(frame);
        }

        fn start(&self, inbox: Inbox) {
            lock(&self.inboxes).push(inbox);
        }
    }

    #[tokio::test]
    async fn relayed_hubs_deliver_each_message_once_on_each() {
        let wire = Wire::default();
        let hubs: Vec<Hub<String, u32>> = (0..3).map(|_| Hub::relayed(8, wire.clone())).collect();
        let mut subs: Vec<_> = hubs.iter().map(|h| h.subscribe(["t".to_owned()])).collect();
        for (n, hub) in hubs.iter().enumerate() {
            assert_eq!(hub.publish(&"t".to_owned(), n as u32), 1);
        }
        for sub in &mut subs {
            let got: Vec<_> = std::iter::from_fn(|| sub.try_recv().ok())
                .map(|d| (d.seq, d.message))
                .collect();
            assert_eq!(got, [(1, 0), (2, 1), (3, 2)]);
        }
    }

    #[tokio::test]
    async fn a_relayed_hub_sends_even_without_subscribers_of_its_own() {
        let wire = Wire::default();
        let a = Hub::<String, String>::relayed(8, wire.clone());
        let b = Hub::<String, String>::relayed(8, wire.clone());
        let mut on_b = b.subscribe(["t".to_owned()]);
        assert_eq!(a.publish(&"t".to_owned(), "x".to_owned()), 0);
        assert_eq!(on_b.try_recv().unwrap().message, "x");
        let frame: serde_json::Value = serde_json::from_str(&lock(&wire.sent)[0]).unwrap();
        assert_eq!(
            (&frame["topic"], &frame["message"]),
            (&"t".into(), &"x".into())
        );
    }

    #[tokio::test]
    async fn a_closed_hub_relays_nothing_and_takes_nothing() {
        let wire = Wire::default();
        let a = Hub::<String, u32>::relayed(8, wire.clone());
        let b = Hub::<String, u32>::relayed(8, wire.clone());
        let mut on_b = b.subscribe(["t".to_owned()]);
        a.close();
        assert_eq!(a.publish(&"t".to_owned(), 1), 0);
        assert!(lock(&wire.sent).is_empty());
        b.close();
        let inbox = &lock(&wire.inboxes)[1];
        assert!(inbox.is_closed());
        assert_eq!(
            inbox
                .deliver(r#"{"origin":1,"topic":"t","message":2}"#)
                .unwrap(),
            0
        );
        assert_eq!(on_b.try_recv(), Err(TryRecvError::Closed));
    }

    #[tokio::test]
    async fn a_loss_the_relay_reports_is_missed_by_every_subscriber() {
        let wire = Wire::default();
        let hub = Hub::<String, u32>::relayed(8, wire.clone());
        let mut on_t = hub.subscribe(["t".to_owned()]);
        let mut on_nothing = hub.subscribe([]);
        hub.publish(&"t".to_owned(), 1);
        assert_eq!(lock(&wire.inboxes)[0].lost(), 2);
        assert_eq!(on_t.try_recv(), Err(TryRecvError::Missed(1)));
        assert_eq!(on_t.try_recv().unwrap().message, 1);
        assert_eq!(on_nothing.try_recv(), Err(TryRecvError::Missed(1)));
        assert_eq!(on_nothing.try_recv(), Err(TryRecvError::Empty));
        hub.close();
        assert_eq!(lock(&wire.inboxes)[0].lost(), 0);
        assert_eq!(on_nothing.try_recv(), Err(TryRecvError::Closed));
    }

    #[tokio::test]
    async fn a_frame_of_other_types_is_refused() {
        let wire = Wire::default();
        let _hub = Hub::<String, u32>::relayed(8, wire.clone());
        let inbox = &lock(&wire.inboxes)[0];
        assert!(inbox.deliver("not json").is_err());
        assert!(
            inbox
                .deliver(r#"{"origin":1,"topic":2,"message":3}"#)
                .is_err()
        );
        assert_eq!(
            inbox
                .deliver(r#"{"origin":1,"topic":"t","message":3}"#)
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn dropping_a_relayed_hub_drops_its_relay() {
        let wire = Wire::default();
        let hub = Hub::<String, u32>::relayed(8, wire.clone());
        let sub = hub.subscribe(["t".to_owned()]);
        // The wire here, and the clone the hub holds as its relay.
        assert_eq!(Arc::strong_count(&wire.inboxes), 2);
        drop((hub, sub));
        assert_eq!(Arc::strong_count(&wire.inboxes), 1);
        assert!(lock(&wire.inboxes)[0].is_closed());
    }

    #[tokio::test]
    async fn many_publishers_and_subscribers_on_threads() {
        let hub = Hub::<u8, u32>::new(1_000);
        let mut subs: Vec<_> = (0..8).map(|_| hub.subscribe([0])).collect();
        let publishers: Vec<_> = (0..4)
            .map(|_| {
                let hub = hub.clone();
                tokio::spawn(async move {
                    for n in 0..200 {
                        hub.publish(&0, n);
                    }
                })
            })
            .collect();
        for p in publishers {
            p.await.unwrap();
        }
        for sub in &mut subs {
            let mut seqs = Vec::new();
            while let Ok(d) = sub.try_recv() {
                seqs.push(d.seq);
            }
            assert_eq!(seqs, (1..=800).collect::<Vec<_>>());
        }
    }
}
