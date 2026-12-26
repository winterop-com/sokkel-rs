//! Live updates for web clients: messages pushed to the clients that read
//! a topic, as they occur, so the clients do not have to poll.
//!
//! The core of the crate is a [`Hub`]. A subscriber reads topics, and the
//! hub sends each message published on a topic to its subscribers. Each
//! subscriber has a buffer of a fixed size. A subscriber that falls behind
//! loses its oldest messages and is told so. A publisher never waits. The
//! wire format is a JSON [`Envelope`] with the topic, a sequence number, a
//! kind and a payload.
//!
//! With the `axum` feature, [`socket::Socket`] serves one WebSocket
//! connection:
//!
//! - a hello that the application authenticates
//! - the topics that the application lets the caller read
//! - what is current, then each change
//! - heartbeats and close codes
//!
//! A [`Relay`] joins the hubs of several servers. A message published on
//! any of them then reaches the clients of all. With the `postgres`
//! feature, [`postgres::PgRelay`] does this on Postgres `LISTEN`/`NOTIFY`.
//!
//! Contents:
//!
//! - [Quick start](#quick-start)
//! - [Topics and the hub](#topics-and-the-hub)
//! - [Falling behind](#falling-behind)
//! - [The wire format](#the-wire-format)
//! - [WebSockets](#websockets)
//! - [Snapshot, then changes](#snapshot-then-changes)
//! - [Heartbeats and close codes](#heartbeats-and-close-codes)
//! - [More than one server](#more-than-one-server)
//! - [Features](#features)
//! - [Not included](#not-included)
//!
//! Runnable programs are in the crate's `examples/` directory:
//!
//! - `cargo run --example ticker`: prices sent to watchers, one of them
//!   slow, in one process.
//! - `cargo run --example chat`: a chat server on axum with rooms, at
//!   `ws://127.0.0.1:8096/live`.
//! - `cargo run --features postgres --example relay`: the hubs of two
//!   servers, joined through Postgres.
//!
//! With `-- check`, each runs once and exits.
//!
//! # Quick start
//!
//! ```
//! use sokkel_live::Hub;
//!
//! # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
//! // One hub for the server, cloned into whatever publishes.
//! let hub: Hub<String, String> = Hub::new(64);
//!
//! // A client reads the topics it may: here, one room.
//! let mut ada = hub.subscribe(["room:lobby".to_owned()]);
//!
//! // Anything that changes publishes, without waiting for anyone.
//! hub.publish(&"room:lobby".to_owned(), "the kettle is on".to_owned());
//!
//! let delivery = ada.recv().await.unwrap();
//! assert_eq!(delivery.topic, "room:lobby");
//! assert_eq!(delivery.seq, 1);
//! assert_eq!(delivery.message, "the kettle is on");
//! # });
//! ```
//!
//! # Topics and the hub
//!
//! A topic is any key that the application chooses ([`Topic`]:
//! `Eq + Hash + Clone`). It can be a string such as `"room:lobby"`, an
//! account's id, or an enum of its own.
//!
//! A [`Subscription`] reads one or more topics, and can
//! [join](Subscription::join) and [leave](Subscription::leave) them later.
//! It receives what is published on any of them, in the order of
//! publication. When it is dropped, it unsubscribes. A topic exists while
//! it has subscribers. A message published to a topic with none is not
//! sent.
//!
//! Each published message has a number on its topic. The numbers start at
//! 1 when the topic gets its first subscriber ([`Delivery::seq`]). Every
//! subscriber of the hub sees the same number for the same message. Thus,
//! if a number is skipped, the client knows that it missed something.
//!
//! The numbers start again when a topic is made again. Each hub keeps its
//! own numbers (see [More than one server](#more-than-one-server)). Thus
//! you can compare them only within one connection.
//!
//! [`Hub`] is a handle that is cheap to clone, and every clone is the same
//! hub. [`Hub::close`] ends every subscription after it receives what it
//! holds. Use it for a server that shuts down, and wait for
//! [`Hub::drained`] before the program exits. The drop of the last handle
//! also closes the hub.
//!
//! # Falling behind
//!
//! Each subscriber holds messages until it receives them, up to the hub's
//! capacity (64 by default). If the buffer of a subscriber is full when a
//! message is published, the **oldest** held message is dropped to make
//! room. The subscriber's next [`recv`] is then [`RecvError::Missed`] with
//! how many were dropped. The call after that continues with the oldest
//! message still held.
//!
//! The hub drops messages on purpose, and does not wait. A publisher is
//! usually a request that changed something. It must not wait for a phone
//! on a slow network, or make the other clients wait. The server must not
//! hold an unlimited number of messages for a client that possibly never
//! catches up.
//!
//! The connection, and not the hub, decides what a client then does about
//! the gap. By default, the WebSocket side closes a client that fell
//! behind ([`socket::Behind::Close`], code 1013). The client then
//! reconnects and gets what is current. In some feeds each message is
//! complete by itself, such as the latest price. Such a feed can continue
//! instead ([`socket::Behind::Skip`]).
//!
//! ```
//! use sokkel_live::{Hub, RecvError};
//!
//! # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
//! let hub = Hub::<&str, u32>::new(2);
//! let mut slow = hub.subscribe(["n"]);
//! for n in 1..=5 {
//!     hub.publish(&"n", n);
//! }
//! assert_eq!(slow.recv().await, Err(RecvError::Missed(3)));
//! assert_eq!(slow.recv().await.map(|d| (d.seq, d.message)), Ok((4, 4)));
//! # });
//! ```
//!
//! [`recv`]: Subscription::recv
//!
//! # The wire format
//!
//! Each message goes to a client as one WebSocket text frame. The format
//! of the crate is a JSON object, the [`Envelope`]:
//!
//! | Field | Type | What |
//! |---|---|---|
//! | `topic` | string or `null` | The topic that it was published on (written with `Display`). `null` for a message sent to this client alone |
//! | `seq` | integer or `null` | Its number on the topic: one more than the previous message there. `null` with no topic |
//! | `kind` | string | What sort of message it is |
//! | `payload` | any JSON, or absent | The content of the message. Its kind gives its shape |
//!
//! ```json
//! {"topic":"room:lobby","seq":12,"kind":"said","payload":{"by":"ada","text":"hello"}}
//! {"topic":null,"seq":null,"kind":"welcome","payload":{"name":"ada"}}
//! ```
//!
//! The application's message type writes `kind` and `payload`. It is an
//! enum with `#[serde(tag = "kind", content = "payload")]`, one variant
//! per kind. [`Outgoing::to_json`] writes the envelope.
//!
//! ```
//! use serde::Serialize;
//! use sokkel_live::{Delivery, Outgoing};
//!
//! #[derive(Clone, Serialize)]
//! #[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
//! enum Chat {
//!     Said { by: String, text: String },
//!     Welcome { name: String },
//! }
//!
//! let said = Delivery {
//!     topic: "room:lobby",
//!     seq: 12,
//!     message: Chat::Said { by: "ada".into(), text: "hello".into() },
//! };
//! assert_eq!(
//!     Outgoing::Published(&said).to_json()?,
//!     r#"{"topic":"room:lobby","seq":12,"kind":"said","payload":{"by":"ada","text":"hello"}}"#,
//! );
//! let welcome = Chat::Welcome { name: "ada".into() };
//! assert_eq!(
//!     Outgoing::<&str, Chat>::Direct(&welcome).to_json()?,
//!     r#"{"topic":null,"seq":null,"kind":"welcome","payload":{"name":"ada"}}"#,
//! );
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! A client in TypeScript reads it with a union over the kinds:
//!
//! ```ts
//! type Envelope<K extends string, P> = { topic: string | null; seq: number | null; kind: K; payload: P }
//! type ChatMessage =
//!     | Envelope<'said', { by: string; text: string }>
//!     | Envelope<'welcome', { name: string }>
//! ```
//!
//! For each topic, the client keeps the last `seq` that it saw. If the
//! next number is not one more, the client missed messages, and must
//! reconnect for what is current. `@winterop-com/sokkel-api`'s
//! `connectLive` does both with its `envelope` option. The application
//! decides what a client sends. The crate's examples also send
//! `{"kind": ..., "payload": ...}`.
//!
//! The crate recommends the format, but does not require it.
//! [`socket::Feed::encode`] writes each frame. Thus an application with a
//! wire format of its own can keep it, and move to the envelope when its
//! clients do.
//!
//! # WebSockets
//!
//! With the `axum` feature, the application implements [`socket::Feed`]:
//!
//! - [`authenticate`](socket::Feed::authenticate) reads the first text
//!   message of the client, its hello. It says who the caller is, or
//!   refuses. The token comes in the first message because browsers cannot
//!   set headers on a WebSocket.
//! - [`topics`](socket::Feed::topics) says which topics that caller reads.
//!   The application does the authorization.
//! - [`snapshot`](socket::Feed::snapshot) gives what is current for the
//!   caller.
//! - [`receive`](socket::Feed::receive) answers what the client sends
//!   later. It can join or leave topics (again, as the application allows)
//!   or close.
//! - [`recheck`](socket::Feed::recheck) asks again whether the caller may
//!   still read, if [`recheck_every`](socket::Socket::recheck_every) is
//!   set. Thus a connection does not outlive a sign-out or a removed role.
//!   It keeps the caller, replaces it, or refuses and closes.
//! - [`encode`](socket::Feed::encode) writes a message as a text frame.
//!
//! [`socket::Socket`] runs one connection through it.
//! [`upgrade`](socket::Socket::upgrade) answers axum's `WebSocketUpgrade`:
//!
//! ```
//! # #[cfg(feature = "axum")] {
//! use axum::{Router, extract::{State, WebSocketUpgrade}, response::Response, routing::get};
//! use serde::{Deserialize, Serialize};
//! use sokkel_live::socket::{Feed, Refusal, Reply, Socket};
//! use sokkel_live::{Hub, Outgoing};
//!
//! #[derive(Clone, Serialize)]
//! #[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
//! enum Out {
//!     Welcome { name: String },
//!     Said { by: String, text: String },
//! }
//!
//! #[derive(Deserialize)]
//! #[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
//! enum In {
//!     Hello { name: String },
//!     Say { text: String },
//! }
//!
//! #[derive(Clone)]
//! struct Lobby {
//!     hub: Hub<String, Out>,
//! }
//!
//! impl Feed for Lobby {
//!     type Topic = String;
//!     type Message = Out;
//!     type Caller = String; // the name given in the hello
//!
//!     async fn authenticate(&self, hello: Option<&str>) -> Result<String, Refusal<Out>> {
//!         match hello.and_then(|h| serde_json::from_str(h).ok()) {
//!             Some(In::Hello { name }) if !name.is_empty() => Ok(name),
//!             _ => Err(Refusal::new()),
//!         }
//!     }
//!
//!     async fn topics(&self, _name: &String) -> Vec<String> {
//!         vec!["lobby".into()]
//!     }
//!
//!     async fn snapshot(&self, name: &String) -> Vec<Out> {
//!         vec![Out::Welcome { name: name.clone() }]
//!     }
//!
//!     async fn receive(&self, name: &String, text: &str) -> Reply<String, Out> {
//!         if let Ok(In::Say { text }) = serde_json::from_str(text) {
//!             self.hub.publish(&"lobby".into(), Out::Said { by: name.clone(), text });
//!         }
//!         Reply::none()
//!     }
//!
//!     fn encode(&self, out: Outgoing<'_, String, Out>) -> Option<String> {
//!         out.to_json().ok()
//!     }
//! }
//!
//! async fn live(State(lobby): State<Lobby>, ws: WebSocketUpgrade) -> Response {
//!     Socket::new(lobby.hub.clone(), lobby).upgrade(ws)
//! }
//!
//! let lobby = Lobby { hub: Hub::default() };
//! let app: Router = Router::new().route("/live", get(live)).with_state(lobby);
//! # let _ = app;
//! # }
//! ```
//!
//! # Snapshot, then changes
//!
//! Some clients hold state (the open orders, the people in a room). Such a
//! client needs the whole state before it can use the changes to it. Thus
//! a connection does these steps:
//!
//! 1. It subscribes to its topics.
//! 2. It sends the [snapshot](socket::Feed::snapshot).
//! 3. It sends what was published since the subscription.
//!
//! Because it subscribes first, it loses nothing that is published while
//! the snapshot is read. But a change can then arrive that the snapshot
//! already shows. Thus apply changes in a way that lets you see one twice.
//! For example, replace a record by its id, and do not add to a count.
//!
//! Nothing is replayed. A client that reconnects gets the snapshot again.
//! This is also how it recovers when it falls behind.
//!
//! # Heartbeats and close codes
//!
//! A connection pings its client every 30 seconds
//! ([`ping_every`](socket::Socket::ping_every)). Browsers answer pings by
//! themselves, and the page does not see them. If nothing, not even a
//! pong, comes from a client for two intervals, the client is considered
//! gone and is closed. Thus a phone that lost its network does not keep a
//! subscription open.
//!
//! Each write also has a deadline, 10 seconds by default
//! ([`write_within`](socket::Socket::write_within)). A client that stops
//! reading fills its connection. A write that cannot finish then drops the
//! connection ([`socket::Ended::Stalled`]), and does not hold its
//! subscription forever. The crate sends these closes:
//!
//! | Code | Reason | When |
//! |---|---|---|
//! | 1008 | `unauthorized` | The hello, or a [recheck](socket::Feed::recheck), was refused ([`socket::Close::UNAUTHORIZED`], the default of a [`socket::Refusal`]) |
//! | 1013 | `behind` | The client fell behind ([`socket::Close::BEHIND`]). Reconnect for what is current |
//! | 1001 | `silent` | No answer to pings for two intervals ([`socket::Close::SILENT`]) |
//! | 1001 | `closing` | The hub was closed: the server is shutting down ([`socket::Close::CLOSING`]) |
//!
//! A [`socket::Refusal`] or a [`socket::Reply`] can close with any other
//! code. The codes 4000 to 4999 are for the application.
//!
//! A message from a client can have 64 KiB at most
//! ([`max_message`](socket::Socket::max_message)). The server does not
//! keep a larger message in memory: the connection ends, with no close
//! code. [`upgrade`](socket::Socket::upgrade) sets the limit. A handler
//! that calls [`serve`](socket::Socket::serve) sets the limits on its
//! `WebSocketUpgrade`.
//!
//! # More than one server
//!
//! A hub is in one process. A message published on one server reaches the
//! clients connected to that server. An application on several servers
//! makes the hub of each server with a [`Relay`] ([`Hub::relayed`]). The
//! relay carries what each hub publishes to the others.
//!
//! Every hub then delivers every message to its own subscribers, once. The
//! hub that published it delivers it at once, as without a relay. It
//! ignores the message when the relay brings it back. The other hubs
//! deliver it when it arrives.
//!
//! The relay is a trait, so the application chooses the transport.
//! [`postgres::PgRelay`] (the `postgres` feature) uses the database that
//! the servers already share. A message broker would implement the same
//! methods. Topics and messages go between processes as JSON. Thus a
//! relayed hub needs them to be `Serialize` and `Deserialize`. A hub
//! without a relay does not.
//!
//! Sequence numbers stay per process, because each hub numbers what it
//! delivers. Thus the same message can have different numbers on two
//! servers. Messages published on different servers at the same time can
//! reach two servers in different orders. The subscribers of one server
//! all see the same order. A client must compare numbers only within one
//! connection. If it reconnects, to the same server or another, it starts
//! again from the snapshot, which is what is current.
//!
//! A relay can lose messages (a dropped connection, a queue that was
//! full). The relay logs the loss. The numbers are those of each hub, so
//! they show no gap to the subscribers on the processes that missed the
//! messages. If a client must not miss a change, it must reconnect for
//! what is current. It can do so from time to time, or when the
//! application tells it to.
//!
//! # Features
//!
//! | Feature | Default | What it adds |
//! |---|---|---|
//! | `axum` | yes | The [`socket`] module: [`socket::Feed`] and [`socket::Socket`] on axum's WebSocket |
//! | `postgres` | no | The [`postgres`] module: [`postgres::PgRelay`], a [`Relay`] on Postgres `LISTEN`/`NOTIFY`, with its table and migration (sqlx) |
//!
//! Without features, the crate is the hub, the [`Relay`] trait and the
//! envelope. It then uses only `tokio`'s `sync`, `serde` and `serde_json`.
//!
//! # Not included
//!
//! - **Relays other than Postgres.** A message broker or Redis can
//!   implement [`Relay`]. The crate has only [`postgres::PgRelay`].
//! - **Replay.** Messages are not kept after they are received. A client
//!   cannot ask for those after a sequence number. After a reconnect, it
//!   gets the snapshot.
//! - **Server-sent events and long polling.** WebSockets only.
//! - **Binary frames.** Text only. Binary messages from clients are
//!   ignored.
//! - **A client.** The crate has no client of its own. A client must obey
//!   the wire format above.

#![warn(missing_docs)]

#[cfg(feature = "postgres")]
#[doc(hidden)]
pub mod doc_support;
mod envelope;
mod hub;
#[cfg(feature = "postgres")]
pub mod postgres;
mod relay;
#[cfg(feature = "axum")]
pub mod socket;

pub use envelope::{Envelope, Outgoing};
pub use hub::{DEFAULT_CAPACITY, Delivery, Hub, RecvError, Subscription, Topic, TryRecvError};
pub use relay::{Inbox, Relay};
