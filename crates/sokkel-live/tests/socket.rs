//! The WebSocket side through a real socket: an axum server on a local
//! port, and tokio-tungstenite as the client.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::{State, WebSocketUpgrade};
use axum::response::Response;
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use sokkel_live::socket::{Behind, Close, Ended, Feed, Refusal, Reply, Socket};
use sokkel_live::{Envelope, Hub, Outgoing};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
enum Out {
    Hi {
        name: String,
    },
    Note {
        n: u32,
    },
    Blob {
        data: String,
    },
    Refused,
    Revoked,
    /// Who the connection's caller is now, as `receive` sees them.
    Caller {
        name: String,
    },
}

/// What `recheck` answers.
#[derive(Clone, Copy, Debug, Default)]
enum Recheck {
    /// The default: unchanged.
    #[default]
    Keep,
    /// The caller becomes `name` plus "+".
    Promote,
    /// Refused, with 4003.
    Revoke,
    /// Unchanged, after this long.
    Slow(Duration),
}

#[derive(Clone)]
struct Test {
    hub: Hub<String, Out>,
    /// What each connection's `serve` returned.
    ended: mpsc::UnboundedSender<Ended>,
    behind: Behind,
    ping: Option<Duration>,
    hello_within: Duration,
    write_within: Duration,
    /// The hellos authenticate was called with.
    hellos: Arc<Mutex<Vec<Option<String>>>>,
    recheck_every: Option<Duration>,
    recheck: Arc<Mutex<Recheck>>,
    /// How many rechecks were started.
    rechecks: Arc<Mutex<u32>>,
    /// The limit that `/upgrade` sets, or none for the default.
    max_message: Option<usize>,
}

impl Feed for Test {
    type Topic = String;
    type Message = Out;
    type Caller = String;

    async fn authenticate(&self, hello: Option<&str>) -> Result<String, Refusal<Out>> {
        self.hellos.lock().unwrap().push(hello.map(str::to_owned));
        match hello {
            Some(name) if !name.starts_with("bad") => Ok(name.to_owned()),
            _ => Err(Refusal::new().with_message(Out::Refused)),
        }
    }

    /// Each caller reads their own topic and "all".
    async fn topics(&self, name: &String) -> Vec<String> {
        vec![format!("inbox:{name}"), "all".into()]
    }

    async fn snapshot(&self, name: &String) -> Vec<Out> {
        if name == "flood" {
            // Published after subscribing, before the connection reads:
            // more than its buffer holds.
            for n in 1..=10 {
                self.hub.publish(&"inbox:flood".into(), Out::Note { n });
            }
        }
        vec![Out::Hi { name: name.clone() }]
    }

    async fn recheck(&self, name: &String) -> Result<Option<String>, Refusal<Out>> {
        *self.rechecks.lock().unwrap() += 1;
        let answer = *self.recheck.lock().unwrap();
        match answer {
            Recheck::Keep => Ok(None),
            Recheck::Promote => Ok(Some(format!("{name}+"))),
            Recheck::Revoke => Err(Refusal::new()
                .with_message(Out::Revoked)
                .with_close(Close::new(4003, "revoked"))),
            Recheck::Slow(wait) => {
                tokio::time::sleep(wait).await;
                Ok(None)
            }
        }
    }

    async fn receive(&self, name: &String, text: &str) -> Reply<String, Out> {
        match text.split_once(' ') {
            Some(("who", _)) => Reply::none().send(Out::Caller { name: name.clone() }),
            Some(("join", topic)) => Reply::none().join(topic.to_owned()),
            Some(("leave", topic)) => Reply::none().leave(topic.to_owned()),
            Some(("echo", n)) => Reply::none().send(Out::Note {
                n: n.parse().unwrap_or(0),
            }),
            Some(("bye", _)) => Reply::none()
                .send(Out::Note { n: 0 })
                .close(Close::new(4000, "bye")),
            _ => Reply::none(),
        }
    }

    fn encode(&self, out: Outgoing<'_, String, Out>) -> Option<String> {
        out.to_json().ok()
    }
}

async fn live(State(test): State<Test>, ws: WebSocketUpgrade) -> Response {
    let socket = Socket::new(test.hub.clone(), test.clone())
        .hello_within(test.hello_within)
        .write_within(test.write_within)
        .ping_every(test.ping)
        .recheck_every(test.recheck_every)
        .when_behind(test.behind);
    ws.on_upgrade(move |s| async move {
        let ended = socket.serve(s).await;
        let _ = test.ended.send(ended);
    })
}

/// As an application's handler ends: the socket does the upgrade.
async fn upgrade(State(test): State<Test>, ws: WebSocketUpgrade) -> Response {
    let socket = Socket::new(test.hub.clone(), test.clone()).hello_within(test.hello_within);
    match test.max_message {
        Some(bytes) => socket.max_message(bytes).upgrade(ws),
        None => socket.upgrade(ws),
    }
}

struct Server {
    url: String,
    hub: Hub<String, Out>,
    ended: mpsc::UnboundedReceiver<Ended>,
    hellos: Arc<Mutex<Vec<Option<String>>>>,
    recheck: Arc<Mutex<Recheck>>,
    rechecks: Arc<Mutex<u32>>,
}

async fn server(configure: impl FnOnce(&mut Test)) -> Server {
    let (tx, rx) = mpsc::unbounded_channel();
    let mut test = Test {
        hub: Hub::new(4),
        ended: tx,
        behind: Behind::Close,
        ping: None,
        hello_within: Duration::from_secs(5),
        write_within: Duration::from_secs(5),
        hellos: Arc::default(),
        recheck_every: None,
        recheck: Arc::default(),
        rechecks: Arc::default(),
        max_message: None,
    };
    configure(&mut test);
    let hub = test.hub.clone();
    let hellos = test.hellos.clone();
    let recheck = test.recheck.clone();
    let rechecks = test.rechecks.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/live", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/live", get(live))
        .route("/upgrade", get(upgrade))
        .with_state(test);
    tokio::spawn(async move { axum::serve(listener, app).await });
    Server {
        url,
        hub,
        ended: rx,
        hellos,
        recheck,
        rechecks,
    }
}

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(url: &str, hello: &str) -> Client {
    let (mut client, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    client.send(Message::text(hello)).await.unwrap();
    client
}

/// The next frame that is not a ping, within 5 seconds.
async fn next(client: &mut Client) -> Message {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let frame = tokio::time::timeout_at(deadline, client.next())
            .await
            .expect("a frame within 5 seconds")
            .expect("the stream is open")
            .expect("a frame");
        if !matches!(frame, Message::Ping(_) | Message::Pong(_)) {
            return frame;
        }
    }
}

async fn envelope(client: &mut Client) -> Envelope<Out> {
    match next(client).await {
        Message::Text(text) => serde_json::from_str(&text).unwrap(),
        other => panic!("expected a text frame, got {other:?}"),
    }
}

async fn closed_with(client: &mut Client) -> (u16, String) {
    match next(client).await {
        Message::Close(Some(frame)) => (u16::from(frame.code), frame.reason.to_string()),
        other => panic!("expected a close, got {other:?}"),
    }
}

async fn ended(server: &mut Server) -> Ended {
    tokio::time::timeout(Duration::from_secs(5), server.ended.recv())
        .await
        .unwrap()
        .unwrap()
}

/// Wait until `topic` has `n` subscribers: the connection has subscribed.
async fn subscribed(hub: &Hub<String, Out>, topic: &str, n: usize) {
    for _ in 0..500 {
        if hub.subscribers(&topic.to_owned()) == n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("{topic} never had {n} subscribers");
}

#[tokio::test]
async fn sends_the_snapshot_then_what_is_published_on_the_callers_topics() {
    let s = server(|_| {}).await;
    let mut ada = connect(&s.url, "ada").await;
    let mut bo = connect(&s.url, "bo").await;

    let hi = envelope(&mut ada).await;
    assert_eq!((hi.topic, hi.seq), (None, None));
    assert_eq!(hi.message, Out::Hi { name: "ada".into() });
    envelope(&mut bo).await;
    subscribed(&s.hub, "all", 2).await;

    s.hub.publish(&"inbox:ada".into(), Out::Note { n: 1 });
    s.hub.publish(&"all".into(), Out::Note { n: 2 });
    let first = envelope(&mut ada).await;
    assert_eq!(
        (first.topic.as_deref(), first.seq, first.message),
        (Some("inbox:ada"), Some(1), Out::Note { n: 1 })
    );
    let second = envelope(&mut ada).await;
    assert_eq!(
        (second.topic.as_deref(), second.seq),
        (Some("all"), Some(1))
    );
    // Bo reads "all" but not ada's topic.
    let to_bo = envelope(&mut bo).await;
    assert_eq!(
        (to_bo.topic.as_deref(), to_bo.message),
        (Some("all"), Out::Note { n: 2 })
    );
}

#[tokio::test]
async fn a_refused_hello_gets_the_message_and_1008() {
    let mut s = server(|_| {}).await;
    let mut client = connect(&s.url, "bad token").await;
    assert_eq!(envelope(&mut client).await.message, Out::Refused);
    assert_eq!(
        closed_with(&mut client).await,
        (1008, "unauthorized".into())
    );
    assert_eq!(ended(&mut s).await, Ended::Refused);
    assert_eq!(s.hub.subscriptions(), 0);
}

#[tokio::test]
async fn no_hello_in_time_is_authenticated_as_none() {
    let mut s = server(|t| t.hello_within = Duration::from_millis(50)).await;
    let (mut client, _) = tokio_tungstenite::connect_async(&s.url).await.unwrap();
    assert_eq!(envelope(&mut client).await.message, Out::Refused);
    assert_eq!(closed_with(&mut client).await.0, 1008);
    assert_eq!(ended(&mut s).await, Ended::Refused);
    assert_eq!(*s.hellos.lock().unwrap(), [None]);
}

#[tokio::test]
async fn a_client_that_falls_behind_is_closed_with_1013() {
    let mut s = server(|_| {}).await;
    let mut client = connect(&s.url, "flood").await;
    assert_eq!(
        envelope(&mut client).await.message,
        Out::Hi {
            name: "flood".into()
        }
    );
    assert_eq!(closed_with(&mut client).await, (1013, "behind".into()));
    // Ten published, four held: six dropped.
    assert_eq!(ended(&mut s).await, Ended::Behind { missed: 6 });
    assert_eq!(s.hub.subscriptions(), 0);
}

#[tokio::test]
async fn with_skip_a_client_that_falls_behind_gets_what_is_left() {
    let s = server(|t| t.behind = Behind::Skip).await;
    let mut client = connect(&s.url, "flood").await;
    envelope(&mut client).await;
    let mut seqs = Vec::new();
    for _ in 0..4 {
        seqs.push(envelope(&mut client).await.seq.unwrap());
    }
    // The oldest six were dropped; the gap shows in the numbers.
    assert_eq!(seqs, [7, 8, 9, 10]);
    s.hub.publish(&"all".into(), Out::Note { n: 11 });
    assert_eq!(envelope(&mut client).await.topic.as_deref(), Some("all"));
}

#[tokio::test]
async fn replies_send_join_leave_and_close() {
    let mut s = server(|_| {}).await;
    let mut client = connect(&s.url, "ada").await;
    envelope(&mut client).await;

    client.send(Message::text("echo 7")).await.unwrap();
    let echo = envelope(&mut client).await;
    assert_eq!((echo.topic, echo.message), (None, Out::Note { n: 7 }));

    client.send(Message::text("join news")).await.unwrap();
    subscribed(&s.hub, "news", 1).await;
    s.hub.publish(&"news".into(), Out::Note { n: 1 });
    assert_eq!(envelope(&mut client).await.topic.as_deref(), Some("news"));

    client.send(Message::text("leave news")).await.unwrap();
    subscribed(&s.hub, "news", 0).await;

    client.send(Message::text("bye now")).await.unwrap();
    assert_eq!(envelope(&mut client).await.message, Out::Note { n: 0 });
    assert_eq!(closed_with(&mut client).await, (4000, "bye".into()));
    assert_eq!(ended(&mut s).await, Ended::ByFeed);
}

#[tokio::test]
async fn pings_keep_a_client_that_answers() {
    let mut s = server(|t| t.ping = Some(Duration::from_millis(40))).await;
    // Tungstenite answers pings while it is read.
    let mut answering = connect(&s.url, "ada").await;
    envelope(&mut answering).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut pings = 0;
    // Five pings span more than two intervals: still open.
    while pings < 5 {
        let frame = tokio::time::timeout_at(deadline, answering.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match frame {
            Message::Ping(_) => pings += 1,
            other => panic!("expected pings, got {other:?}"),
        }
    }
    drop(answering);
    assert_eq!(ended(&mut s).await, Ended::Gone);
}

#[tokio::test]
async fn a_client_that_answers_no_pings_is_closed_with_1001() {
    let mut s = server(|t| t.ping = Some(Duration::from_millis(40))).await;
    // Not read, so it answers nothing.
    let mut silent = connect(&s.url, "bo").await;
    assert_eq!(ended(&mut s).await, Ended::Silent);
    envelope(&mut silent).await;
    assert_eq!(closed_with(&mut silent).await, (1001, "silent".into()));
}

#[tokio::test]
async fn closing_the_hub_closes_every_connection_with_1001() {
    let mut s = server(|_| {}).await;
    let mut client = connect(&s.url, "ada").await;
    envelope(&mut client).await;
    subscribed(&s.hub, "all", 1).await;
    s.hub.close();
    assert_eq!(closed_with(&mut client).await, (1001, "closing".into()));
    assert_eq!(ended(&mut s).await, Ended::HubClosed);
}

#[tokio::test]
async fn a_client_that_leaves_unsubscribes() {
    let mut s = server(|_| {}).await;
    let mut client = connect(&s.url, "ada").await;
    envelope(&mut client).await;
    subscribed(&s.hub, "all", 1).await;
    client.close(None).await.unwrap();
    assert_eq!(ended(&mut s).await, Ended::Gone);
    assert_eq!(s.hub.subscriptions(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_stops_reading_is_dropped_when_a_write_stalls() {
    let mut s = server(|t| {
        t.behind = Behind::Skip;
        t.write_within = Duration::from_millis(300);
    })
    .await;
    let mut client = connect(&s.url, "ada").await;
    envelope(&mut client).await;
    subscribed(&s.hub, "all", 1).await;
    // Big messages, never read: the connection fills, and a write waits.
    let data = "x".repeat(1 << 20);
    let hub = s.hub.clone();
    let publisher = tokio::spawn(async move {
        for _ in 0..400 {
            if hub.subscribers(&"all".to_owned()) == 0 {
                break;
            }
            hub.publish(&"all".into(), Out::Blob { data: data.clone() });
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });
    let why = tokio::time::timeout(Duration::from_secs(20), s.ended.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(why, Ended::Stalled);
    assert_eq!(s.hub.subscriptions(), 0);
    publisher.await.unwrap();
    drop(client);
}

/// Wait until `recheck` has been called `n` times.
async fn rechecked(server: &Server, n: u32) {
    for _ in 0..500 {
        if *server.rechecks.lock().unwrap() >= n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never rechecked {n} times");
}

#[tokio::test]
async fn without_recheck_every_the_caller_is_never_rechecked() {
    let s = server(|_| {}).await;
    let mut client = connect(&s.url, "ada").await;
    envelope(&mut client).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    client.send(Message::text("who ")).await.unwrap();
    assert_eq!(
        envelope(&mut client).await.message,
        Out::Caller { name: "ada".into() }
    );
    assert_eq!(*s.rechecks.lock().unwrap(), 0);
}

#[tokio::test]
async fn a_recheck_that_answers_none_keeps_the_connection_and_its_caller() {
    let s = server(|t| t.recheck_every = Some(Duration::from_millis(20))).await;
    let mut client = connect(&s.url, "ada").await;
    envelope(&mut client).await;
    rechecked(&s, 3).await;
    client.send(Message::text("who ")).await.unwrap();
    assert_eq!(
        envelope(&mut client).await.message,
        Out::Caller { name: "ada".into() }
    );
    subscribed(&s.hub, "all", 1).await;
    s.hub.publish(&"all".into(), Out::Note { n: 1 });
    assert_eq!(envelope(&mut client).await.message, Out::Note { n: 1 });
}

#[tokio::test]
async fn a_recheck_that_answers_a_caller_replaces_it() {
    let s = server(|t| {
        t.recheck_every = Some(Duration::from_millis(20));
        *t.recheck.lock().unwrap() = Recheck::Promote;
    })
    .await;
    let mut client = connect(&s.url, "ada").await;
    envelope(&mut client).await;
    rechecked(&s, 1).await;
    // Stop promoting, then let a recheck that keeps it pass, so the
    // replacement has surely been taken.
    *s.recheck.lock().unwrap() = Recheck::Keep;
    let seen = *s.rechecks.lock().unwrap();
    rechecked(&s, seen + 1).await;
    client.send(Message::text("who ")).await.unwrap();
    let Out::Caller { name } = envelope(&mut client).await.message else {
        panic!("expected the caller");
    };
    assert!(name.starts_with("ada+"), "{name}");
    // The topics stay those of the hello.
    assert_eq!(s.hub.subscribers(&"inbox:ada".to_owned()), 1);
}

#[tokio::test]
async fn a_refused_recheck_sends_its_message_and_closes_with_its_code() {
    let mut s = server(|t| t.recheck_every = Some(Duration::from_millis(30))).await;
    let mut client = connect(&s.url, "ada").await;
    envelope(&mut client).await;
    subscribed(&s.hub, "all", 1).await;
    *s.recheck.lock().unwrap() = Recheck::Revoke;
    assert_eq!(envelope(&mut client).await.message, Out::Revoked);
    assert_eq!(closed_with(&mut client).await, (4003, "revoked".into()));
    assert_eq!(ended(&mut s).await, Ended::Revoked);
    assert_eq!(s.hub.subscriptions(), 0);
}

#[tokio::test]
async fn a_refused_recheck_closes_with_1008_by_default() {
    #[derive(Clone)]
    struct SignedOut(Hub<String, Out>);
    impl Feed for SignedOut {
        type Topic = String;
        type Message = Out;
        type Caller = ();
        async fn authenticate(&self, _: Option<&str>) -> Result<(), Refusal<Out>> {
            Ok(())
        }
        async fn recheck(&self, _: &()) -> Result<Option<()>, Refusal<Out>> {
            Err(Refusal::new())
        }
        async fn topics(&self, _: &()) -> Vec<String> {
            vec!["all".into()]
        }
        fn encode(&self, out: Outgoing<'_, String, Out>) -> Option<String> {
            out.to_json().ok()
        }
    }
    async fn live(State(feed): State<SignedOut>, ws: WebSocketUpgrade) -> Response {
        Socket::new(feed.0.clone(), feed)
            .recheck_every(Some(Duration::from_millis(20)))
            .upgrade(ws)
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/live", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/live", get(live))
        .with_state(SignedOut(Hub::default()));
    tokio::spawn(async move { axum::serve(listener, app).await });
    let mut client = connect(&url, "anyone").await;
    assert_eq!(
        closed_with(&mut client).await,
        (1008, "unauthorized".into())
    );
}

#[tokio::test]
async fn rechecks_run_while_the_client_sends_nothing() {
    // No pings, and the client neither sends nor reads: only the timer
    // can start a recheck.
    let mut s = server(|t| t.recheck_every = Some(Duration::from_millis(20))).await;
    let mut client = connect(&s.url, "ada").await;
    rechecked(&s, 3).await;
    *s.recheck.lock().unwrap() = Recheck::Revoke;
    assert_eq!(ended(&mut s).await, Ended::Revoked);
    envelope(&mut client).await;
    assert_eq!(envelope(&mut client).await.message, Out::Revoked);
    assert_eq!(closed_with(&mut client).await.0, 4003);
}

#[tokio::test]
async fn a_slow_recheck_holds_up_nothing_published() {
    let s = server(|t| {
        t.recheck_every = Some(Duration::from_millis(20));
        *t.recheck.lock().unwrap() = Recheck::Slow(Duration::from_secs(60));
    })
    .await;
    let mut client = connect(&s.url, "ada").await;
    envelope(&mut client).await;
    subscribed(&s.hub, "all", 1).await;
    rechecked(&s, 1).await;
    // A recheck is running, and would for a minute.
    let started = tokio::time::Instant::now();
    s.hub.publish(&"all".into(), Out::Note { n: 1 });
    assert_eq!(envelope(&mut client).await.message, Out::Note { n: 1 });
    client.send(Message::text("echo 2")).await.unwrap();
    assert_eq!(envelope(&mut client).await.message, Out::Note { n: 2 });
    assert!(started.elapsed() < Duration::from_secs(1));
    // The one still running is dropped when the next is due, and the
    // connection carries on.
    rechecked(&s, 3).await;
    s.hub.publish(&"all".into(), Out::Note { n: 3 });
    assert_eq!(envelope(&mut client).await.message, Out::Note { n: 3 });
}

/// The address of the route that ends with `Socket::upgrade`.
fn upgrade_url(server: &Server) -> String {
    server.url.replace("/live", "/upgrade")
}

#[tokio::test]
async fn a_message_over_the_limit_ends_the_connection() {
    let s = server(|_| {}).await;
    let (mut client, _) = tokio_tungstenite::connect_async(upgrade_url(&s))
        .await
        .unwrap();
    // The server can end the connection before the client has sent all.
    let _ = client.send(Message::text("a".repeat(100_000))).await;
    let answer = tokio::time::timeout(Duration::from_secs(5), client.next())
        .await
        .expect("an end within 5 seconds");
    let ended = matches!(answer, None | Some(Err(_)));
    assert!(ended, "the server answered a message over the limit");
    assert!(s.hellos.lock().unwrap().is_empty());
}

#[tokio::test]
async fn max_message_changes_the_limit() {
    let s = server(|t| t.max_message = Some(200_000)).await;
    let hello = "a".repeat(100_000);
    let mut client = connect(&upgrade_url(&s), &hello).await;
    assert_eq!(envelope(&mut client).await.message, Out::Hi { name: hello });
}
