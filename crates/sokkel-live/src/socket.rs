//! The WebSocket side (feature `axum`): one connection from its hello to
//! its close, through the [`Feed`] that the application implements.

use std::borrow::Cow;
use std::future::{Future, pending, ready};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at, timeout, timeout_at};

use crate::envelope::Outgoing;
use crate::hub::{Hub, RecvError, Subscription, Topic};

/// The application's side of a live feed. It says:
///
/// - who may connect, and which topics they read
/// - what is current when they connect
/// - what to do with what they send
/// - how a message is written on the wire
///
/// You must write only [`authenticate`](Feed::authenticate),
/// [`topics`](Feed::topics) and [`encode`](Feed::encode). This is
/// sufficient for a feed that sends nothing when a client connects and
/// ignores what clients send.
///
/// ```
/// use sokkel_live::socket::{Feed, Refusal};
/// use sokkel_live::Outgoing;
///
/// /// Prices of shares, for anyone holding the demo key.
/// struct Prices;
///
/// impl Feed for Prices {
///     type Topic = String; // a share's symbol
///     type Message = u64;  // its price in cents
///     type Caller = ();
///
///     async fn authenticate(&self, hello: Option<&str>) -> Result<(), Refusal<u64>> {
///         if hello == Some("demo-key") { Ok(()) } else { Err(Refusal::new()) }
///     }
///
///     async fn topics(&self, _caller: &()) -> Vec<String> {
///         vec!["ACME".into(), "INITECH".into()]
///     }
///
///     fn encode(&self, out: Outgoing<'_, String, u64>) -> Option<String> {
///         Some(format!("{} {}", out.topic()?, out.message()))
///     }
/// }
/// ```
pub trait Feed: Send + Sync + 'static {
    /// What a client reads: a key of the hub.
    type Topic: Topic;
    /// What is published to clients and sent to them.
    type Message: Clone + Send + Sync + 'static;
    /// Who is connected, as `authenticate` found: an account, a session,
    /// its roles. Every later call for this connection gets it.
    type Caller: Send + Sync + 'static;

    /// Who the caller is, from the first text message that the client
    /// sends (its hello, such as a token). `None` when no text message
    /// came within the time allowed ([`Socket::hello_within`]), or when a
    /// binary one came first. A refusal is sent to the client and the
    /// socket closes.
    fn authenticate(
        &self,
        hello: Option<&str>,
    ) -> impl Future<Output = Result<Self::Caller, Refusal<Self::Message>>> + Send;

    /// The topics that `caller` reads. The application decides them: this
    /// is the authorization of the feed. The connection subscribes to them
    /// before it calls [`snapshot`](Feed::snapshot). Thus it misses
    /// nothing that is published while the snapshot is made.
    fn topics(&self, caller: &Self::Caller) -> impl Future<Output = Vec<Self::Topic>> + Send;

    /// What is current for `caller`. It is sent to them alone, in order,
    /// before anything published. A client that reconnects gets it again,
    /// so there is no need to replay anything. Nothing by default.
    fn snapshot(&self, caller: &Self::Caller) -> impl Future<Output = Vec<Self::Message>> + Send {
        let _ = caller;
        ready(Vec::new())
    }

    /// A text message that `caller` sent after the hello, and what to do
    /// about it. The reply has messages back to this client, topics to
    /// join or leave, or a close. The application decides whether the
    /// caller may join or leave. Ignored by default. Binary messages are
    /// always ignored.
    fn receive(
        &self,
        caller: &Self::Caller,
        text: &str,
    ) -> impl Future<Output = Reply<Self::Topic, Self::Message>> + Send {
        let _ = (caller, text);
        ready(Reply::none())
    }

    /// Whether `caller` may still read the feed. While the connection is
    /// open, it is asked again every [`Socket::recheck_every`] (never,
    /// unless that is set). Without it, a connection always keeps the
    /// caller that [`authenticate`](Feed::authenticate) found, and
    /// outlives a sign-out or a removed role.
    ///
    /// - `Ok(None)`, the default: no change.
    /// - `Ok(Some(caller))`: the caller is replaced, and later calls get
    ///   the new one. The topics are not asked again. If the topics of a
    ///   caller must change, refuse the caller. The client then
    ///   reconnects.
    /// - `Err(refusal)`: the message of the refusal is sent, and the
    ///   socket closes with its close (1008 by default, as for a refused
    ///   hello). The connection ends with [`Ended::Revoked`].
    ///
    /// A recheck runs beside the connection and does not delay it.
    /// Published messages, the client's messages and pings continue while
    /// it runs. If a recheck still runs when the next is due, it is
    /// dropped, the caller is kept, and the next one starts. If a feed
    /// must close on a slow check, it must put its own timeout around the
    /// check and refuse.
    ///
    /// ```
    /// use std::collections::HashSet;
    /// use std::sync::{Arc, Mutex};
    /// use sokkel_live::socket::{Feed, Refusal};
    /// use sokkel_live::Outgoing;
    ///
    /// /// A feed for signed-in sessions, closed when the session signs out.
    /// struct Sessions { signed_in: Arc<Mutex<HashSet<String>>> }
    ///
    /// impl Sessions {
    ///     fn signed_in(&self, session: &str) -> bool {
    ///         self.signed_in.lock().is_ok_and(|set| set.contains(session))
    ///     }
    /// }
    ///
    /// impl Feed for Sessions {
    ///     type Topic = String;
    ///     type Message = String;
    ///     type Caller = String; // the session
    ///
    ///     async fn authenticate(&self, hello: Option<&str>) -> Result<String, Refusal<String>> {
    ///         match hello {
    ///             Some(session) if self.signed_in(session) => Ok(session.to_owned()),
    ///             _ => Err(Refusal::new()),
    ///         }
    ///     }
    ///
    ///     async fn recheck(&self, session: &String) -> Result<Option<String>, Refusal<String>> {
    ///         if self.signed_in(session) {
    ///             Ok(None)
    ///         } else {
    ///             Err(Refusal::new().with_message("signed out".into()))
    ///         }
    ///     }
    ///
    ///     async fn topics(&self, _session: &String) -> Vec<String> { vec!["news".into()] }
    ///
    ///     fn encode(&self, out: Outgoing<'_, String, String>) -> Option<String> {
    ///         Some(out.message().clone())
    ///     }
    /// }
    /// ```
    fn recheck(
        &self,
        caller: &Self::Caller,
    ) -> impl Future<Output = Result<Option<Self::Caller>, Refusal<Self::Message>>> + Send {
        let _ = caller;
        ready(Ok(None))
    }

    /// The text frame for a message, published or sent to this client
    /// alone. `None` skips it. [`Outgoing::to_json`] writes the crate's
    /// [envelope](crate::Envelope).
    fn encode(&self, out: Outgoing<'_, Self::Topic, Self::Message>) -> Option<String>;
}

/// A WebSocket close: its code and a short reason. The reason has at most
/// 123 bytes, and a longer one is cut.
///
/// ```
/// use sokkel_live::socket::Close;
///
/// assert_eq!(Close::BEHIND.code, 1013);
/// let custom = Close::new(4001, "room closed");
/// assert_eq!(custom.reason, "room closed");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Close {
    /// The close code. 1000 to 1015 are for the protocol (RFC 6455). 4000
    /// to 4999 are for applications.
    pub code: u16,
    /// Why, for people and logs.
    pub reason: Cow<'static, str>,
}

impl Close {
    /// 1000: done, nothing wrong.
    pub const NORMAL: Close = Close::fixed(1000, "");
    /// 1001: the server is shutting down (the hub was closed).
    pub const CLOSING: Close = Close::fixed(1001, "closing");
    /// 1001: the client answered no ping for two intervals, so it is
    /// considered gone.
    pub const SILENT: Close = Close::fixed(1001, "silent");
    /// 1008: the hello was refused. The default of [`Refusal::new`].
    pub const UNAUTHORIZED: Close = Close::fixed(1008, "unauthorized");
    /// 1013: the client fell behind and messages were dropped. Reconnect
    /// for what is current. See [`Behind`].
    pub const BEHIND: Close = Close::fixed(1013, "behind");

    const fn fixed(code: u16, reason: &'static str) -> Close {
        Close {
            code,
            reason: Cow::Borrowed(reason),
        }
    }

    /// A close with `code` and `reason`.
    ///
    /// ```
    /// let close = sokkel_live::socket::Close::new(4000, format!("moved to {}", "room 2"));
    /// assert_eq!((close.code, close.reason.as_ref()), (4000, "moved to room 2"));
    /// ```
    pub fn new(code: u16, reason: impl Into<Cow<'static, str>>) -> Close {
        Close {
            code,
            reason: reason.into(),
        }
    }

    fn frame(&self) -> CloseFrame {
        let mut end = self.reason.len().min(123);
        while !self.reason.is_char_boundary(end) {
            end -= 1;
        }
        CloseFrame {
            code: self.code,
            reason: self.reason[..end].into(),
        }
    }
}

/// Why a hello, or a caller on a [recheck](Feed::recheck), was refused. It
/// has an optional message for the client, sent before the close, and the
/// close.
///
/// ```
/// use sokkel_live::socket::{Close, Refusal};
///
/// let refusal = Refusal::new().with_message("sign in first");
/// assert_eq!(refusal.close, Close::UNAUTHORIZED);
/// assert_eq!(refusal.message, Some("sign in first"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal<M> {
    /// Sent to the client, encoded as a direct message, before the close.
    pub message: Option<M>,
    /// The close: [`Close::UNAUTHORIZED`] unless changed.
    pub close: Close,
}

impl<M> Refusal<M> {
    /// A refusal with no message, which closes with
    /// [`Close::UNAUTHORIZED`].
    ///
    /// ```
    /// let r = sokkel_live::socket::Refusal::<()>::new();
    /// assert!(r.message.is_none());
    /// ```
    pub fn new() -> Self {
        Refusal {
            message: None,
            close: Close::UNAUTHORIZED,
        }
    }

    /// Sends `message` before the close.
    ///
    /// ```
    /// let r = sokkel_live::socket::Refusal::new().with_message(42);
    /// assert_eq!(r.message, Some(42));
    /// ```
    pub fn with_message(mut self, message: M) -> Self {
        self.message = Some(message);
        self
    }

    /// Closes with `close` instead.
    ///
    /// ```
    /// use sokkel_live::socket::{Close, Refusal};
    /// let r = Refusal::<()>::new().with_close(Close::new(4003, "banned"));
    /// assert_eq!(r.close.code, 4003);
    /// ```
    pub fn with_close(mut self, close: Close) -> Self {
        self.close = close;
        self
    }
}

impl<M> Default for Refusal<M> {
    fn default() -> Self {
        Refusal::new()
    }
}

/// What to do about a message that a client sent ([`Feed::receive`]):
/// messages back to it, topics to join and leave, and whether to close.
/// They are applied in that order.
///
/// ```
/// use sokkel_live::socket::Reply;
///
/// // A client asked to move from one room to another.
/// let reply: Reply<String, String> = Reply::none()
///     .leave("room:1".into())
///     .join("room:2".into())
///     .send("you are in room 2".into());
/// # let _ = reply;
/// ```
#[derive(Clone, Debug)]
pub struct Reply<T, M> {
    send: Vec<M>,
    join: Vec<T>,
    leave: Vec<T>,
    close: Option<Close>,
}

impl<T, M> Reply<T, M> {
    /// Nothing to do.
    ///
    /// ```
    /// let _ = sokkel_live::socket::Reply::<u8, u8>::none();
    /// ```
    pub fn none() -> Self {
        Reply {
            send: Vec::new(),
            join: Vec::new(),
            leave: Vec::new(),
            close: None,
        }
    }

    /// Sends `message` to this client alone.
    ///
    /// ```
    /// let _ = sokkel_live::socket::Reply::<u8, &str>::none().send("noted");
    /// ```
    pub fn send(mut self, message: M) -> Self {
        self.send.push(message);
        self
    }

    /// Also subscribes this connection to `topic`. The application must
    /// first decide that the caller may read it.
    ///
    /// ```
    /// let _ = sokkel_live::socket::Reply::<&str, ()>::none().join("news");
    /// ```
    pub fn join(mut self, topic: T) -> Self {
        self.join.push(topic);
        self
    }

    /// Unsubscribes this connection from `topic`.
    ///
    /// ```
    /// let _ = sokkel_live::socket::Reply::<&str, ()>::none().leave("news");
    /// ```
    pub fn leave(mut self, topic: T) -> Self {
        self.leave.push(topic);
        self
    }

    /// Closes the connection, after it sends what the reply sends.
    ///
    /// ```
    /// use sokkel_live::socket::{Close, Reply};
    /// let _ = Reply::<u8, &str>::none().send("bye").close(Close::NORMAL);
    /// ```
    pub fn close(mut self, close: Close) -> Self {
        self.close = Some(close);
        self
    }
}

impl<T, M> Default for Reply<T, M> {
    fn default() -> Self {
        Reply::none()
    }
}

/// What a connection does when its client falls behind. The client's
/// buffer in the hub was then full, and the oldest messages were dropped
/// ([`RecvError::Missed`]).
///
/// ```
/// assert_eq!(sokkel_live::socket::Behind::default(), sokkel_live::socket::Behind::Close);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Behind {
    /// Close with [`Close::BEHIND`] (1013), the default. Some clients keep
    /// their state from a snapshot and the changes after it. Such a client
    /// cannot repair a gap, and would show a wrong state and not know it.
    /// When it is closed, it reconnects and gets what is current.
    #[default]
    Close,
    /// Continue with the messages still held, and do not repair the gap.
    /// It is for feeds where each message is complete by itself (the
    /// latest price, a position). It is also for clients that refresh by
    /// other means.
    Skip,
}

/// Why a connection ended, as [`Socket::serve`] returns it.
///
/// ```
/// let why = sokkel_live::socket::Ended::Behind { missed: 3 };
/// assert_ne!(why, sokkel_live::socket::Ended::Gone);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Ended {
    /// The client closed, or the connection was lost.
    Gone,
    /// [`Feed::authenticate`] refused the hello.
    Refused,
    /// [`Feed::recheck`] refused the caller of an open connection.
    Revoked,
    /// The client fell behind and [`Behind::Close`] closed it.
    Behind {
        /// How many messages were dropped.
        missed: u64,
    },
    /// The client answered no ping for two intervals.
    Silent,
    /// A write did not finish in time ([`Socket::write_within`]). The
    /// client stopped reading, and its connection is full.
    Stalled,
    /// The hub was closed.
    HubClosed,
    /// A [`Reply`] closed it.
    ByFeed,
}

/// One WebSocket connection to a feed: the hello, the snapshot, then what
/// is published on the caller's topics until one side closes.
///
/// In order, a connection:
///
/// 1. waits for the client's first text message, for 10 seconds by default
///    ([`hello_within`](Socket::hello_within)), and gives it to
///    [`Feed::authenticate`]. A [`Refusal`] sends its message, closes with
///    its code (1008 by default) and ends the connection.
/// 2. subscribes to [`Feed::topics`] in the hub.
/// 3. sends [`Feed::snapshot`], each message encoded as
///    [`Outgoing::Direct`].
/// 4. sends each message published on its topics
///    ([`Outgoing::Published`]).
///
/// While it is open, a connection also does this:
///
/// - It gives each text message that the client sends to
///   [`Feed::receive`], and applies its [`Reply`].
/// - It pings the client every 30 seconds by default
///   ([`ping_every`](Socket::ping_every)). It closes with
///   [`Close::SILENT`] when nothing comes from the client for two
///   intervals. Browsers answer pings by themselves.
/// - It closes with [`Close::BEHIND`] when the client falls behind, or
///   continues, with [`Behind::Skip`].
/// - It closes with [`Close::CLOSING`] when the hub closes.
/// - If [`recheck_every`](Socket::recheck_every) is set, it asks
///   [`Feed::recheck`] on that timer whether the caller may still read. If
///   not, it closes as for a refused hello.
///
/// Every write has a deadline, 10 seconds by default
/// ([`write_within`](Socket::write_within)). A client that stops reading
/// fills its connection. Without a deadline, it would hold a write, the
/// heartbeat and the subscription forever. A write that misses the
/// deadline drops the connection ([`Ended::Stalled`]).
///
/// ```no_run
/// use axum::{Router, extract::{State, WebSocketUpgrade}, response::Response, routing::get};
/// use sokkel_live::{Hub, Outgoing, socket::{Feed, Refusal, Socket}};
///
/// #[derive(Clone)]
/// struct Board { hub: Hub<String, String> }
///
/// impl Feed for Board {
///     type Topic = String;
///     type Message = String;
///     type Caller = String;
///
///     async fn authenticate(&self, hello: Option<&str>) -> Result<String, Refusal<String>> {
///         match hello {
///             Some(name) if !name.is_empty() => Ok(name.to_owned()),
///             _ => Err(Refusal::new()),
///         }
///     }
///     async fn topics(&self, _name: &String) -> Vec<String> { vec!["board".into()] }
///     fn encode(&self, out: Outgoing<'_, String, String>) -> Option<String> {
///         Some(out.message().clone())
///     }
/// }
///
/// async fn live(State(board): State<Board>, ws: WebSocketUpgrade) -> Response {
///     Socket::new(board.hub.clone(), board).upgrade(ws)
/// }
///
/// # async fn run() {
/// let board = Board { hub: Hub::default() };
/// let app: Router = Router::new().route("/live", get(live)).with_state(board);
/// # }
/// ```
#[must_use = "a socket does nothing until upgraded or served"]
pub struct Socket<F: Feed> {
    feed: F,
    hub: Hub<F::Topic, F::Message>,
    hello_within: Duration,
    write_within: Duration,
    ping_every: Option<Duration>,
    recheck_every: Option<Duration>,
    behind: Behind,
    max_message: usize,
}

/// The default of [`Socket::max_message`]: 64 KiB.
const MAX_MESSAGE: usize = 64 * 1024;

impl<F: Feed> Socket<F> {
    /// A connection to `feed` that receives from `hub`, with the defaults:
    ///
    /// - 10 seconds for the hello and for each write
    /// - a ping every 30 seconds
    /// - a client that falls behind is closed
    /// - the caller is not rechecked
    /// - a message from the client can have 64 KiB at most
    ///
    /// ```
    /// # use sokkel_live::{Hub, Outgoing, socket::{Feed, Refusal, Socket}};
    /// # struct Quiet;
    /// # impl Feed for Quiet {
    /// #     type Topic = u8; type Message = u8; type Caller = ();
    /// #     async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<u8>> { Ok(()) }
    /// #     async fn topics(&self, _: &()) -> Vec<u8> { vec![] }
    /// #     fn encode(&self, _: Outgoing<'_, u8, u8>) -> Option<String> { None }
    /// # }
    /// let socket = Socket::new(Hub::default(), Quiet);
    /// # let _ = socket;
    /// ```
    pub fn new(hub: Hub<F::Topic, F::Message>, feed: F) -> Self {
        Socket {
            feed,
            hub,
            hello_within: Duration::from_secs(10),
            write_within: Duration::from_secs(10),
            ping_every: Some(Duration::from_secs(30)),
            recheck_every: None,
            behind: Behind::Close,
            max_message: MAX_MESSAGE,
        }
    }

    /// How long the client has to send its hello after the upgrade.
    ///
    /// ```
    /// # use sokkel_live::{Hub, Outgoing, socket::{Feed, Refusal, Socket}};
    /// # struct Quiet;
    /// # impl Feed for Quiet {
    /// #     type Topic = u8; type Message = u8; type Caller = ();
    /// #     async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<u8>> { Ok(()) }
    /// #     async fn topics(&self, _: &()) -> Vec<u8> { vec![] }
    /// #     fn encode(&self, _: Outgoing<'_, u8, u8>) -> Option<String> { None }
    /// # }
    /// let socket = Socket::new(Hub::default(), Quiet).hello_within(std::time::Duration::from_secs(5));
    /// # let _ = socket;
    /// ```
    pub fn hello_within(mut self, within: Duration) -> Self {
        self.hello_within = within;
        self
    }

    /// How long a write to the client can take. After that, the connection
    /// is dropped as stalled ([`Ended::Stalled`]).
    ///
    /// ```
    /// # use sokkel_live::{Hub, Outgoing, socket::{Feed, Refusal, Socket}};
    /// # struct Quiet;
    /// # impl Feed for Quiet {
    /// #     type Topic = u8; type Message = u8; type Caller = ();
    /// #     async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<u8>> { Ok(()) }
    /// #     async fn topics(&self, _: &()) -> Vec<u8> { vec![] }
    /// #     fn encode(&self, _: Outgoing<'_, u8, u8>) -> Option<String> { None }
    /// # }
    /// let socket = Socket::new(Hub::default(), Quiet).write_within(std::time::Duration::from_secs(3));
    /// # let _ = socket;
    /// ```
    pub fn write_within(mut self, within: Duration) -> Self {
        self.write_within = within;
        self
    }

    /// How often to ping the client. With `None`, it never pings, and
    /// never closes a silent client.
    ///
    /// ```
    /// # use sokkel_live::{Hub, Outgoing, socket::{Feed, Refusal, Socket}};
    /// # struct Quiet;
    /// # impl Feed for Quiet {
    /// #     type Topic = u8; type Message = u8; type Caller = ();
    /// #     async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<u8>> { Ok(()) }
    /// #     async fn topics(&self, _: &()) -> Vec<u8> { vec![] }
    /// #     fn encode(&self, _: Outgoing<'_, u8, u8>) -> Option<String> { None }
    /// # }
    /// let socket = Socket::new(Hub::default(), Quiet).ping_every(Some(std::time::Duration::from_secs(15)));
    /// # let _ = socket;
    /// ```
    pub fn ping_every(mut self, every: Option<Duration>) -> Self {
        self.ping_every = every.filter(|d| !d.is_zero());
        self
    }

    /// How often to ask [`Feed::recheck`] whether the caller may still
    /// read. With `None`, the default, it never asks. The first recheck
    /// comes one interval after the connection opens.
    ///
    /// A recheck runs beside the connection, so a slow one delays nothing.
    /// If one still runs when the next is due, it is dropped, the caller
    /// is kept, and the next one starts.
    ///
    /// ```
    /// # use sokkel_live::{Hub, Outgoing, socket::{Feed, Refusal, Socket}};
    /// # struct Quiet;
    /// # impl Feed for Quiet {
    /// #     type Topic = u8; type Message = u8; type Caller = ();
    /// #     async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<u8>> { Ok(()) }
    /// #     async fn topics(&self, _: &()) -> Vec<u8> { vec![] }
    /// #     fn encode(&self, _: Outgoing<'_, u8, u8>) -> Option<String> { None }
    /// # }
    /// let socket = Socket::new(Hub::default(), Quiet).recheck_every(Some(std::time::Duration::from_secs(60)));
    /// # let _ = socket;
    /// ```
    pub fn recheck_every(mut self, every: Option<Duration>) -> Self {
        self.recheck_every = every.filter(|d| !d.is_zero());
        self
    }

    /// What to do when the client falls behind. See [`Behind`].
    ///
    /// ```
    /// # use sokkel_live::{Hub, Outgoing, socket::{Behind, Feed, Refusal, Socket}};
    /// # struct Quiet;
    /// # impl Feed for Quiet {
    /// #     type Topic = u8; type Message = u8; type Caller = ();
    /// #     async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<u8>> { Ok(()) }
    /// #     async fn topics(&self, _: &()) -> Vec<u8> { vec![] }
    /// #     fn encode(&self, _: Outgoing<'_, u8, u8>) -> Option<String> { None }
    /// # }
    /// let socket = Socket::new(Hub::default(), Quiet).when_behind(Behind::Skip);
    /// # let _ = socket;
    /// ```
    pub fn when_behind(mut self, behind: Behind) -> Self {
        self.behind = behind;
        self
    }

    /// The largest message that the client can send, in bytes. The
    /// default is 64 KiB. The same number limits each frame of a message.
    ///
    /// [`upgrade`](Socket::upgrade) sets the limit on the connection. The
    /// server does not keep a larger message in memory: the connection
    /// ends. The limit does not apply to what the server sends.
    ///
    /// ```
    /// # use sokkel_live::{Hub, Outgoing, socket::{Feed, Refusal, Socket}};
    /// # struct Quiet;
    /// # impl Feed for Quiet {
    /// #     type Topic = u8; type Message = u8; type Caller = ();
    /// #     async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<u8>> { Ok(()) }
    /// #     async fn topics(&self, _: &()) -> Vec<u8> { vec![] }
    /// #     fn encode(&self, _: Outgoing<'_, u8, u8>) -> Option<String> { None }
    /// # }
    /// let socket = Socket::new(Hub::default(), Quiet).max_message(1024 * 1024);
    /// # let _ = socket;
    /// ```
    pub fn max_message(mut self, bytes: usize) -> Self {
        self.max_message = bytes;
        self
    }

    /// Answers a WebSocket upgrade request, then runs
    /// [`serve`](Socket::serve) on the socket. It is usually the last call
    /// of an axum handler. It sets [`max_message`](Socket::max_message) on
    /// the connection.
    ///
    /// ```
    /// # use sokkel_live::{Hub, Outgoing, socket::{Feed, Refusal, Socket}};
    /// # #[derive(Clone)]
    /// # struct Quiet;
    /// # impl Feed for Quiet {
    /// #     type Topic = u8; type Message = u8; type Caller = ();
    /// #     async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<u8>> { Ok(()) }
    /// #     async fn topics(&self, _: &()) -> Vec<u8> { vec![] }
    /// #     fn encode(&self, _: Outgoing<'_, u8, u8>) -> Option<String> { None }
    /// # }
    /// use axum::{extract::{State, WebSocketUpgrade}, response::Response};
    ///
    /// async fn live(State(hub): State<Hub<u8, u8>>, ws: WebSocketUpgrade) -> Response {
    ///     Socket::new(hub, Quiet).upgrade(ws)
    /// }
    /// ```
    pub fn upgrade(self, ws: WebSocketUpgrade) -> Response {
        ws.max_message_size(self.max_message)
            .max_frame_size(self.max_message)
            .on_upgrade(move |socket| async move {
                self.serve(socket).await;
            })
    }

    /// Runs an upgraded socket until it ends, and says why it ended. It is
    /// for a handler that logs or counts how connections end. If you do
    /// not need that, use [`upgrade`](Socket::upgrade).
    ///
    /// The handler does the upgrade, so [`max_message`](Socket::max_message)
    /// does not apply. Set the limits of the connection on the
    /// `WebSocketUpgrade`, as the example shows. Without them, axum allows
    /// a message of 64 MiB.
    ///
    /// ```
    /// # use sokkel_live::{Hub, Outgoing, socket::{Feed, Refusal, Socket}};
    /// # #[derive(Clone)]
    /// # struct Quiet;
    /// # impl Feed for Quiet {
    /// #     type Topic = u8; type Message = u8; type Caller = ();
    /// #     async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<u8>> { Ok(()) }
    /// #     async fn topics(&self, _: &()) -> Vec<u8> { vec![] }
    /// #     fn encode(&self, _: Outgoing<'_, u8, u8>) -> Option<String> { None }
    /// # }
    /// use axum::{extract::{State, WebSocketUpgrade}, response::Response};
    /// use sokkel_live::socket::Ended;
    ///
    /// async fn live(State(hub): State<Hub<u8, u8>>, ws: WebSocketUpgrade) -> Response {
    ///     let socket = Socket::new(hub, Quiet);
    ///     let limit = 64 * 1024;
    ///     ws.max_message_size(limit).max_frame_size(limit).on_upgrade(|s| async move {
    ///         if let Ended::Behind { missed } = socket.serve(s).await {
    ///             eprintln!("a client fell {missed} messages behind");
    ///         }
    ///     })
    /// }
    /// ```
    pub async fn serve(self, mut socket: WebSocket) -> Ended {
        let hello = match hello(&mut socket, self.hello_within).await {
            Hello::Text(text) => Some(text),
            Hello::Nothing => None,
            Hello::Gone => return Ended::Gone,
        };
        let caller = match self.feed.authenticate(hello.as_deref()).await {
            Ok(caller) => caller,
            Err(refusal) => {
                if let Some(m) = &refusal.message
                    && self.send(&mut socket, Outgoing::Direct(m)).await.is_err()
                {
                    return Ended::Refused;
                }
                self.close(&mut socket, &refusal.close).await;
                return Ended::Refused;
            }
        };
        let mut sub = self.hub.subscribe(self.feed.topics(&caller).await);
        for m in self.feed.snapshot(&caller).await {
            if let Err(ended) = self.send(&mut socket, Outgoing::Direct(&m)).await {
                return ended;
            }
        }
        match self.run(&mut socket, caller, &mut sub).await {
            Ok(never) => match never {},
            Err(ended) => ended,
        }
    }

    /// The connection after the snapshot, until it ends: the end is the
    /// error, so `?` ends it.
    async fn run(
        &self,
        socket: &mut WebSocket,
        caller: F::Caller,
        sub: &mut Subscription<F::Topic, F::Message>,
    ) -> Result<std::convert::Infallible, Ended> {
        // Shared with a recheck in flight, which runs beside the loop and
        // so cannot borrow it.
        let mut caller = Arc::new(caller);
        let mut heard = Instant::now();
        let mut pings = self.ping_every.map(ticker);
        let mut rechecks = self.recheck_every.map(ticker);
        let mut checking: Option<Recheck<'_, F>> = None;
        loop {
            tokio::select! {
                out = sub.recv() => match out {
                    Ok(d) => self.send(socket, Outgoing::Published(&d)).await?,
                    Err(RecvError::Missed(missed)) => match self.behind {
                        Behind::Skip => {}
                        Behind::Close => {
                            self.close(socket, &Close::BEHIND).await;
                            return Err(Ended::Behind { missed });
                        }
                    },
                    Err(RecvError::Closed) => {
                        self.close(socket, &Close::CLOSING).await;
                        return Err(Ended::HubClosed);
                    }
                },
                inbound = socket.recv() => {
                    heard = Instant::now();
                    match inbound {
                        Some(Ok(Message::Text(text))) => {
                            let reply = self.feed.receive(&caller, text.as_str()).await;
                            self.apply(socket, sub, reply).await?;
                        }
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return Err(Ended::Gone),
                        // Binary is ignored; pings are answered by axum,
                        // and a pong only shows the client is there.
                        Some(Ok(_)) => {}
                    }
                },
                () = tick(&mut pings) => {
                    let Some(every) = self.ping_every else { continue };
                    if heard.elapsed() >= every * 2 {
                        self.close(socket, &Close::SILENT).await;
                        return Err(Ended::Silent);
                    }
                    self.write(socket, Message::Ping(Bytes::new())).await?;
                },
                () = tick(&mut rechecks) => {
                    // One still running is dropped: the caller is kept
                    // until a check answers otherwise.
                    let held = Arc::clone(&caller);
                    checking = Some(Box::pin(async move { self.feed.recheck(&held).await }));
                },
                checked = finish(&mut checking) => {
                    checking = None;
                    match checked {
                        Ok(None) => {}
                        Ok(Some(rechecked)) => caller = Arc::new(rechecked),
                        Err(refusal) => {
                            if let Some(m) = &refusal.message {
                                self.send(socket, Outgoing::Direct(m))
                                    .await
                                    .map_err(|_| Ended::Revoked)?;
                            }
                            self.close(socket, &refusal.close).await;
                            return Err(Ended::Revoked);
                        }
                    }
                },
            }
        }
    }

    /// Apply a reply; the end, if it ended the connection.
    async fn apply(
        &self,
        socket: &mut WebSocket,
        sub: &mut Subscription<F::Topic, F::Message>,
        reply: Reply<F::Topic, F::Message>,
    ) -> Result<(), Ended> {
        for m in &reply.send {
            self.send(socket, Outgoing::Direct(m)).await?;
        }
        for topic in reply.join {
            sub.join(topic);
        }
        for topic in &reply.leave {
            sub.leave(topic);
        }
        if let Some(c) = &reply.close {
            self.close(socket, c).await;
            return Err(Ended::ByFeed);
        }
        Ok(())
    }

    /// Send a message. A message the feed does not encode is skipped.
    async fn send(
        &self,
        socket: &mut WebSocket,
        out: Outgoing<'_, F::Topic, F::Message>,
    ) -> Result<(), Ended> {
        match self.feed.encode(out) {
            Some(text) => self.write(socket, Message::Text(text.into())).await,
            None => Ok(()),
        }
    }

    /// Write a frame within the deadline: [`Ended::Gone`] when the
    /// connection failed, [`Ended::Stalled`] when the write did not finish.
    async fn write(&self, socket: &mut WebSocket, frame: Message) -> Result<(), Ended> {
        match timeout(self.write_within, socket.send(frame)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(Ended::Gone),
            Err(_) => Err(Ended::Stalled),
        }
    }

    async fn close(&self, socket: &mut WebSocket, close: &Close) {
        // The client may be gone already, or not reading; there is no one
        // to tell then.
        let _ = self
            .write(socket, Message::Close(Some(close.frame())))
            .await;
    }
}

enum Hello {
    Text(String),
    Nothing,
    Gone,
}

/// The first text message, within `within`. Pings and pongs before it are
/// passed over; a binary message counts as no hello.
async fn hello(socket: &mut WebSocket, within: Duration) -> Hello {
    let deadline = Instant::now() + within;
    loop {
        match timeout_at(deadline, socket.recv()).await {
            Err(_) => return Hello::Nothing,
            Ok(Some(Ok(Message::Text(text)))) => return Hello::Text(text.to_string()),
            Ok(Some(Ok(Message::Binary(_)))) => return Hello::Nothing,
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {}
            Ok(Some(Ok(Message::Close(_))) | Some(Err(_)) | None) => return Hello::Gone,
        }
    }
}

/// A recheck in flight, beside the connection's loop.
type Recheck<'a, F> = Pin<Box<dyn Future<Output = Rechecked<F>> + Send + 'a>>;

/// What [`Feed::recheck`] answers.
type Rechecked<F> = Result<Option<<F as Feed>::Caller>, Refusal<<F as Feed>::Message>>;

/// A timer whose first tick is one interval away, and which waits after a
/// late tick rather than catching up.
fn ticker(every: Duration) -> Interval {
    let mut ticks = interval_at(Instant::now() + every, every);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ticks
}

/// The timer's next tick; never, without one.
async fn tick(timer: &mut Option<Interval>) {
    match timer {
        Some(ticks) => {
            ticks.tick().await;
        }
        None => pending().await,
    }
}

/// What the recheck in flight answers; never, when none is.
async fn finish<T>(checking: &mut Option<Pin<Box<dyn Future<Output = T> + Send + '_>>>) -> T {
    match checking {
        Some(check) => check.as_mut().await,
        None => pending().await,
    }
}
