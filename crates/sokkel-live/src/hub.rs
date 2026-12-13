//! The hub: topics, subscribers, and the fan-out between them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::Notify;

/// How many messages a subscriber's buffer holds when the hub is made with
/// [`Hub::default`].
pub const DEFAULT_CAPACITY: usize = 64;

/// What a topic needs to be: a key the hub can keep in a map and hand to
/// each subscriber. Implemented for every type that is `Eq + Hash + Clone`
/// and can cross threads, such as `String`, `u64`, a UUID or an enum of
/// the application's own.
pub trait Topic: Eq + Hash + Clone + Send + Sync + 'static {}

impl<T: Eq + Hash + Clone + Send + Sync + 'static> Topic for T {}

/// A message as a subscriber receives it: the topic it was published on,
/// its number on that topic, and the message.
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
    /// The message's number on its topic: one more than the message
    /// published on the topic before it, starting at 1 when the topic gets
    /// its first subscriber. Every subscriber of the topic sees the same
    /// number for the same message, so a gap means messages were missed.
    pub seq: u64,
    /// The message.
    pub message: M,
}

/// Why [`Subscription::recv`] gave no message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecvError {
    /// The subscriber fell behind: its buffer was full and this many of the
    /// oldest messages were dropped to make room. The next call receives
    /// the oldest message still held.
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

/// Fans messages out from publishers to the subscribers of each topic.
///
/// A hub is a handle: cloning it is cheap and every clone is the same hub.
/// Publishing never waits: each subscriber has a buffer of a fixed size
/// (its [capacity](Hub::capacity)), and a subscriber whose buffer is full
/// loses its oldest message to make room for the new one, and hears how
/// many it lost on its next [`recv`](Subscription::recv). A slow client
/// so never holds up the request that published, nor the other clients,
/// and never makes the server hold more than `capacity` messages for it.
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
    /// The [`Hub`] handles alive; the hub closes when the last is dropped.
    handles: AtomicUsize,
}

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
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    topics: HashMap::new(),
                    queues: HashMap::new(),
                    next_id: 0,
                }),
                capacity: capacity.max(1),
                closed: AtomicBool::new(false),
                handles: AtomicUsize::new(1),
            }),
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

    /// A subscriber to `topics`, receiving what is published on any of them
    /// from now on, in the order it is published. More topics can be
    /// [joined](Subscription::join) later. Dropping the subscription
    /// unsubscribes.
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

    /// Send `message` to every subscriber of `topic`, and say how many
    /// there were. With none, the message goes nowhere and the topic's
    /// numbering does not move. Never waits: a full buffer drops its oldest
    /// message instead.
    ///
    /// ```
    /// let hub = sokkel_live::Hub::<&str, u32>::new(8);
    /// assert_eq!(hub.publish(&"nobody", 1), 0);
    /// let _a = hub.subscribe(["room"]);
    /// let _b = hub.subscribe(["room"]);
    /// assert_eq!(hub.publish(&"room", 2), 2);
    /// ```
    pub fn publish(&self, topic: &T, message: M) -> usize {
        let mut state = lock(&self.shared.state);
        // Checked under the lock that closing takes, so no message lands
        // after a subscriber has been told the hub is closed.
        if self.shared.closed.load(Ordering::Acquire) {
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
                    self.shared.capacity,
                );
                reached += 1;
            }
        }
        reached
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

    /// Close the hub, for a server shutting down: publishing does nothing
    /// from now on, and each subscriber receives what it holds, then
    /// [`RecvError::Closed`]. Dropping the last handle to a hub closes it
    /// too.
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

impl<T, M> Shared<T, M> {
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

/// One subscriber: the messages published on its topics, in order, held
/// in a buffer of the hub's [capacity](Hub::capacity) until received.
///
/// Made by [`Hub::subscribe`]; dropping it unsubscribes from every topic.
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
    /// The next message, waiting for one if none is held. Messages come in
    /// the order they were published, across all the subscription's
    /// topics. After falling behind, the first call says how many were
    /// missed ([`RecvError::Missed`]) and the next continues with the
    /// oldest message still held. Safe to cancel, as in a `select!`:
    /// nothing is lost.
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

    /// The next message if one is held, without waiting.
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

    /// Receive what is published on `topic` from now on, too. False if
    /// already subscribed to it.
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
        state
            .topics
            .entry(topic)
            .or_insert_with(|| TopicState {
                seq: 0,
                members: Vec::new(),
            })
            .members
            .push(self.id);
        true
    }

    /// Stop receiving what is published on `topic`. Messages of it already
    /// held are still received. False if not subscribed to it.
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
        remove_member(&mut state, topic, self.id);
        true
    }

    /// The topics subscribed to, in no particular order.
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

fn remove_member<T: Topic, M>(state: &mut State<T, M>, topic: &T, id: u64) {
    if let Some(entry) = state.topics.get_mut(topic) {
        entry.members.retain(|m| *m != id);
        if entry.members.is_empty() {
            state.topics.remove(topic);
        }
    }
}

impl<T: Topic, M> Drop for Subscription<T, M> {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        for topic in &self.topics {
            remove_member(&mut state, topic, self.id);
        }
        state.queues.remove(&self.id);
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
