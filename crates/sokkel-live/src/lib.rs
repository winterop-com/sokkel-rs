//! Live updates for web clients: messages pushed to the clients that read
//! a topic, as they happen, so the clients need not poll.
//!
//! The crate's core is a [`Hub`]: topics a subscriber reads, and the
//! fan-out of each message published on a topic to its subscribers, each
//! through a buffer of a fixed size. A subscriber that falls behind loses
//! its oldest messages and is told so; a publisher never waits. The wire
//! format is a JSON [`Envelope`] with the topic, a sequence number, a kind
//! and a payload. With the `axum` feature, [`socket::Socket`] serves one
//! WebSocket connection: a hello the application authenticates, the
//! topics it decides the caller may read, what is current, then each
//! change, with heartbeats and close codes. A [`Relay`] joins the hubs of
//! several servers, so a message published on any reaches the clients of
//! all; with the `postgres` feature, [`postgres::PgRelay`] does it on
//! Postgres `LISTEN`/`NOTIFY`.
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
//! Runnable programs are in the crate's `examples/` directory: `cargo run
//! --example ticker` (prices fanned out to watchers, one of them slow, in
//! one process), `cargo run --example chat` (a chat server on axum with
//! rooms, at `ws://127.0.0.1:8096/live`) and `cargo run --features
//! postgres --example relay` (two servers' hubs joined through Postgres).
//! Each takes `-- check` to run once and exit.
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
//! A topic is any key the application chooses ([`Topic`]: `Eq + Hash +
//! Clone`): a string such as `"room:lobby"`, an account's id, an enum of
//! its own. A [`Subscription`] reads one or more topics, and can
//! [join](Subscription::join) and [leave](Subscription::leave) them
//! later; it receives what is published on any of them, in the order it
//! was published, and dropping it unsubscribes. A topic exists while it
//! has subscribers: publishing to one with none sends nothing.
//!
//! Each message published is numbered on its topic, starting at 1 when
//! the topic gets its first subscriber ([`Delivery::seq`]). Every
//! subscriber of the hub sees the same number for the same message, so a
//! client that sees a number skipped knows it missed something. The
//! numbers start again when a topic is made again, and each hub keeps its
//! own (see [More than one server](#more-than-one-server)), so they
//! compare only within one connection.
//!
//! [`Hub`] is a handle, cheap to clone, and every clone is the same hub.
//! [`Hub::close`] (or dropping the last handle) ends every subscription
//! once it has received what it holds, for a server shutting down.
//!
//! # Falling behind
//!
//! Each subscriber holds up to the hub's capacity of messages (64 by
//! default) until it receives them. When a message is published to a
//! subscriber whose buffer is full, the **oldest** held message is
//! dropped to make room, and the subscriber's next [`recv`] is
//! [`RecvError::Missed`] with how many were dropped; the call after
//! continues with the oldest message still held.
//!
//! Dropping rather than waiting is the point: a publisher is usually a
//! request that changed something, and it must not wait on a phone on a
//! slow network, nor make the other clients wait, nor make the server
//! hold an unbounded backlog for a client that may never catch up.
//!
//! What a client then does about the gap is the connection's policy, not
//! the hub's. The WebSocket side closes a client that fell behind
//! ([`socket::Behind::Close`], code 1013), so it reconnects and gets what
//! is current; a feed of messages that stand alone, such as the latest
//! price, can carry on instead ([`socket::Behind::Skip`]).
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
//! Each message goes to a client as one WebSocket text frame. The crate's
//! format is a JSON object, the [`Envelope`]:
//!
//! | Field | Type | What |
//! |---|---|---|
//! | `topic` | string or `null` | The topic it was published on (written with `Display`); `null` for a message sent to this client alone |
//! | `seq` | integer or `null` | Its number on the topic: one more than the previous message there; `null` with no topic |
//! | `kind` | string | What sort of message it is |
//! | `payload` | any JSON, or absent | The message's content, shaped by its kind |
//!
//! ```json
//! {"topic":"room:lobby","seq":12,"kind":"said","payload":{"by":"ada","text":"hello"}}
//! {"topic":null,"seq":null,"kind":"welcome","payload":{"name":"ada"}}
//! ```
//!
//! The application's message type writes `kind` and `payload`: an enum
//! with `#[serde(tag = "kind", content = "payload")]`, one variant per
//! kind. [`Outgoing::to_json`] writes the envelope.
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
//! A client in TypeScript follows it with a union over the kinds:
//!
//! ```ts
//! type Envelope<K extends string, P> = { topic: string | null; seq: number | null; kind: K; payload: P }
//! type ChatMessage =
//!     | Envelope<'said', { by: string; text: string }>
//!     | Envelope<'welcome', { name: string }>
//! ```
//!
//! and keeps, per topic, the last `seq` it saw: a number that is not one
//! more means it missed messages, and should reconnect for what is
//! current. `@winterop-com/sokkel-api`'s `connectLive` does both with its
//! `envelope` option. What a client sends is the application's own; the
//! crate's examples send `{"kind": ..., "payload": ...}` too.
//!
//! The format is the crate's recommendation, not a requirement:
//! [`socket::Feed::encode`] writes each frame, so an application with a
//! wire format of its own keeps it, and moves to the envelope when its
//! clients do.
//!
//! # WebSockets
//!
//! With the `axum` feature, the application implements [`socket::Feed`]:
//!
//! - [`authenticate`](socket::Feed::authenticate) reads the client's
//!   first text message, its hello (browsers cannot set headers on a
//!   WebSocket, so a token comes in the first message), and says who is
//!   calling, or refuses;
//! - [`topics`](socket::Feed::topics) says which topics that caller
//!   reads: the authorization is the application's;
//! - [`snapshot`](socket::Feed::snapshot) gives what is current for the
//!   caller;
//! - [`receive`](socket::Feed::receive) answers what the client sends
//!   later, and may join or leave topics (again, as the application
//!   allows) or close;
//! - [`recheck`](socket::Feed::recheck), with
//!   [`recheck_every`](socket::Socket::recheck_every) set, asks again
//!   whether the caller may still read, so a connection does not outlive
//!   a sign-out or a removed role: it keeps the caller, replaces it, or
//!   refuses and closes;
//! - [`encode`](socket::Feed::encode) writes a message as a text frame.
//!
//! [`socket::Socket`] drives one connection through it, and
//! [`upgrade`](socket::Socket::upgrade) answers axum's
//! `WebSocketUpgrade`:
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
//! A client that holds state (the open orders, the people in a room)
//! needs it whole before the changes to it mean anything. A connection
//! therefore subscribes to its topics first, then sends the
//! [snapshot](socket::Feed::snapshot), then what was published since.
//! Subscribing first means nothing published while the snapshot is read
//! is lost; a change may then arrive that the snapshot already shows, so
//! changes should be applied in a way that tolerates seeing one twice
//! (replace a record by its id, rather than add to a count).
//!
//! Nothing is replayed: a client that reconnects gets the snapshot again,
//! which is also how it recovers from falling behind.
//!
//! # Heartbeats and close codes
//!
//! A connection pings its client every 30 seconds
//! ([`ping_every`](socket::Socket::ping_every)); browsers answer pings
//! themselves, unseen by the page. A client from which nothing, not even a
//! pong, has come for two intervals is taken to be gone and closed, so a
//! phone that lost its network does not keep a subscription open. Each
//! write has a deadline too, 10 seconds by default
//! ([`write_within`](socket::Socket::write_within)): a client that stops
//! reading fills its connection, and a write that cannot finish drops it
//! ([`socket::Ended::Stalled`]) rather than holding its subscription
//! forever. The closes the crate sends:
//!
//! | Code | Reason | When |
//! |---|---|---|
//! | 1008 | `unauthorized` | The hello, or a [recheck](socket::Feed::recheck), was refused ([`socket::Close::UNAUTHORIZED`], the default of a [`socket::Refusal`]) |
//! | 1013 | `behind` | The client fell behind ([`socket::Close::BEHIND`]); reconnect for what is current |
//! | 1001 | `silent` | No answer to pings for two intervals ([`socket::Close::SILENT`]) |
//! | 1001 | `closing` | The hub was closed: the server is shutting down ([`socket::Close::CLOSING`]) |
//!
//! A [`socket::Refusal`] or a [`socket::Reply`] can close with any other
//! code; 4000 to 4999 are the application's.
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
//! A hub lives in one process: a message published on one server reaches
//! the clients connected to that server. An application on several
//! servers makes each server's hub with a [`Relay`] ([`Hub::relayed`]),
//! which carries what each hub publishes to the others. Every hub then
//! delivers every message to its own subscribers, once: the one that
//! published delivers it at once, as without a relay, and ignores it when
//! the relay brings it back; the others deliver it when it arrives.
//!
//! The relay is a trait, so the transport is the application's choice:
//! [`postgres::PgRelay`] (the `postgres` feature) uses the database the
//! servers already share; a message broker would implement the same two
//! methods. Topics and messages cross as JSON, so a relayed hub needs
//! them `Serialize` and `Deserialize`; a hub without a relay needs
//! neither.
//!
//! Sequence numbers stay per process. Each hub numbers what it delivers,
//! so the same message may have one number on one server and another
//! on the next, and messages published on different servers at once may
//! reach two servers in different orders (each server's subscribers all
//! see its one order). A client compares numbers within one connection,
//! as it already must: one that reconnects, to the same server or another,
//! starts again from the snapshot, which is what is current.
//!
//! A relay may lose messages (a dropped connection, a queue that was full).
//! The subscribers on the processes that missed them see no gap, since
//! the numbering is their own hub's; the relay logs the loss. A client
//! that must not miss a change reconnects for what is current, now and
//! then or when the application tells it to.
//!
//! # Features
//!
//! | Feature | Default | What it adds |
//! |---|---|---|
//! | `axum` | yes | The [`socket`] module: [`socket::Feed`] and [`socket::Socket`] on axum's WebSocket |
//! | `postgres` | no | The [`postgres`] module: [`postgres::PgRelay`], a [`Relay`] on Postgres `LISTEN`/`NOTIFY`, with its table and migration (sqlx) |
//!
//! Without features the crate is the hub, the [`Relay`] trait and the
//! envelope, on `tokio`'s `sync` alone, `serde` and `serde_json`.
//!
//! # Not included
//!
//! - **Relays other than Postgres.** A message broker or Redis implements
//!   [`Relay`]; the crate has only [`postgres::PgRelay`].
//! - **Replay.** Messages are not kept after they are received, and a
//!   client cannot ask for those after a sequence number; a reconnect
//!   gets the snapshot.
//! - **Server-sent events and long polling.** WebSockets only.
//! - **Binary frames.** Text only; binary messages from clients are
//!   ignored.
//! - **A client.** The wire format above is what a client follows; the
//!   crate has no client of its own.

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
