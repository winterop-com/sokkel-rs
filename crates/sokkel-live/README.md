# sokkel-live

Live updates for web clients: messages pushed to the clients that read a
topic, as they happen, so the clients need not poll. A hub fans each
message out to the subscribers of its topic through bounded buffers; a
JSON envelope carries the topic, a sequence number, a kind and a payload;
with the `axum` feature, one WebSocket connection is served from a hello
the application authenticates, through the topics it decides the caller
may read and what is current, to each change, with heartbeats and close
codes. A relay joins the hubs of several servers; with the `postgres`
feature, one on Postgres `LISTEN`/`NOTIFY`.

- [Quick start](#quick-start)
- [What it does](#what-it-does)
- [The wire format](#the-wire-format)
- [WebSockets](#websockets)
- [Close codes](#close-codes)
- [More than one server](#more-than-one-server)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Not included](#not-included)

The API documentation (`cargo doc -p sokkel-live --open`) is the full
guide, with a tested example for every part.

## Quick start

```rust
use sokkel_live::Hub;

// One hub for the server, cloned into whatever publishes.
let hub: Hub<String, String> = Hub::new(64);

// A client reads the topics it may: here, one room.
let mut ada = hub.subscribe(["room:lobby".to_owned()]);

// Anything that changes publishes, without waiting for anyone.
hub.publish(&"room:lobby".to_owned(), "the kettle is on".to_owned());

let delivery = ada.recv().await?;
assert_eq!((delivery.topic.as_str(), delivery.seq), ("room:lobby", 1));
```

## What it does

- **Topics** are any key the application chooses (`Eq + Hash + Clone`): a
  string, an account's id, an enum. A subscription reads one or more,
  joins and leaves them later, and unsubscribes when dropped.
- **Fan-out never waits.** Each subscriber holds up to the hub's capacity
  of messages (64 by default). When one more comes for a full buffer, the
  oldest is dropped and the subscriber's next `recv` says how many it
  missed (`RecvError::Missed`). A slow phone never holds up the request
  that published, nor the other clients, nor grows the server's memory.
- **Numbered per topic.** Each message carries its number on its topic,
  the same for every subscriber of the hub, so a client sees a gap.
- **Closing** the hub (or dropping its last handle) ends every
  subscription once it has read what it holds.

## The wire format

One WebSocket text frame per message, a JSON object:

| Field | Type | What |
|---|---|---|
| `topic` | string or `null` | The topic it was published on; `null` for a message to this client alone (the snapshot, a reply) |
| `seq` | integer or `null` | Its number on the topic, one more than the previous there; `null` with no topic |
| `kind` | string | What sort of message it is |
| `payload` | any JSON, or absent | Its content, shaped by its kind |

```json
{"topic":"room:lobby","seq":12,"kind":"said","payload":{"by":"ada","text":"hello"}}
{"topic":null,"seq":null,"kind":"welcome","payload":{"name":"ada"}}
```

The application's message type is an enum with
`#[serde(tag = "kind", content = "payload")]`; `Outgoing::to_json` adds
`topic` and `seq`. In TypeScript:

```ts
type Envelope<K extends string, P> = { topic: string | null; seq: number | null; kind: K; payload: P }
```

A client keeps the last `seq` per topic; one that is not one more means
messages were missed, and it reconnects for what is current. The format is
a recommendation: an application with a format of its own writes each
frame in `Feed::encode`.

## WebSockets

The application implements `socket::Feed`:

| Method | What it decides |
|---|---|
| `authenticate` | Who is calling, from the first text message (a token, say); or a refusal |
| `topics` | Which topics that caller reads: the authorization is the application's |
| `snapshot` | What is current for the caller, sent before any change |
| `receive` | What to do with a later message: reply, join or leave topics, close |
| `recheck` | Whether the caller may still read, every `recheck_every` (off by default): unchanged, a new caller, or a refusal |
| `encode` | The text frame for a message |

`socket::Socket::new(hub, feed).upgrade(ws)` answers axum's
`WebSocketUpgrade`. A connection subscribes before reading the snapshot,
so nothing published meanwhile is lost; nothing is replayed, and a client
that reconnects gets the snapshot again. It pings every 30 seconds and
closes a client silent for two intervals; it waits 10 seconds for the
hello, and 10 seconds for each write before dropping a client that has
stopped reading. A client that falls behind is closed with 1013 by default, since a
client of a snapshot and its changes cannot repair a gap; `Behind::Skip`
carries on instead, for messages that stand alone.

A connection keeps the caller `authenticate` found, so without more it
outlives a sign-out or a removed role. `Socket::recheck_every(Some(d))`
asks `Feed::recheck` every `d`, whether the client sends anything or not:
`Ok(None)` keeps the caller, `Ok(Some(caller))` replaces it (the topics
are not asked again), and a refusal sends its message and closes as a
refused hello does, 1008 by default (`Ended::Revoked`). A recheck runs
beside the connection, so a slow one holds up no published message; one
still running when the next is due is dropped, the caller kept, and the
next started.

## Close codes

| Code | Reason | When |
|---|---|---|
| 1008 | `unauthorized` | The hello, or a recheck, was refused (a refusal may choose another code) |
| 1013 | `behind` | The client fell behind; reconnect for what is current |
| 1001 | `silent` | No answer to pings for two intervals |
| 1001 | `closing` | The hub was closed: the server is shutting down |

Codes 4000 to 4999 are the application's, for its refusals and replies.

## More than one server

A hub lives in one process. `Hub::relayed(capacity, relay)` joins it to
the hubs of the other servers through a `Relay`, so a message published on
any server reaches the subscribers on every one, each once: the publishing
hub delivers it at once and ignores it when the relay brings it back.

```rust
use sokkel_live::Hub;
use sokkel_live::postgres::{DEFAULT_CHANNEL, MIGRATOR, PgRelay};

MIGRATOR.run(&pool).await?; // the relay's table, beside the application's
let relay = PgRelay::connect(&pool, DEFAULT_CHANNEL).await?;
let hub: Hub<String, Message> = Hub::relayed(64, relay);
```

- **Swappable.** `Relay` is two methods, `send` a frame (a JSON text) and
  `start` delivering what arrives to an `Inbox`. `PgRelay` is the one the
  crate has; a message broker implements the same trait.
- **JSON between processes.** A relayed hub needs its topics and messages
  `Serialize` and `Deserialize`; `Hub::new` needs neither.
- **Numbered per process.** Each hub numbers what it delivers, so the
  same message may have different numbers on two servers. A client that
  reconnects, to any server, starts again from the snapshot.
- **A lost connection closes its clients.** A dropped `LISTEN` connection
  is made again, but what was sent meanwhile does not reach that server.
  Once it listens again, the relay tells the hub (`Inbox::lost`): every
  subscriber there misses a message, and its connection closes with
  `behind`, so the client reconnects for what is current.
- **Only what another server watches.** A relay sends a message only when
  another server's hub has a subscriber to its topic: each relay keeps its
  hub's topics in a table and notifies the changes, and holds a message
  nobody else watches for two seconds, in case a subscriber elsewhere has
  just come. Every server on a channel runs release 0.3.0 or later, so
  upgrade them all at once: an older one never says what it watches, and
  the newer ones send it nothing. A relay of your own that wraps
  `PgRelay` passes on `send_on`, `watch` and `unwatch`; the last two have
  no default, so the compiler says so.
- **Lost messages are told.** Messages a relay could not send (its queue
  of 4096 full, or a send that failed) are lost to the other servers; the
  relay notifies that at most every five seconds, naming their topics,
  and the subscribers of those topics on the other servers are told as
  for a lost connection. A client that must not miss a change still asks
  for what is current from time to time.
- **Postgres specifics.** One channel, its name the application's. A
  message over `NOTIFY`'s 8000 bytes is stored in an unlogged table and
  its id notified; rows are deleted after a minute. Messages queued while
  a send runs go in one transaction, with `synchronous_commit` off, since
  Postgres commits notifying transactions one at a time under one lock
  for the whole server. A few hundred messages a second is far within
  that; the module documentation says where it stops being so.

## Examples

- `cargo run -p sokkel-live --example ticker`: prices fanned out to
  watchers in one process, one of them too slow to keep up.
- `cargo run -p sokkel-live --example chat`: a chat server on axum at
  `ws://127.0.0.1:8096/live`, with rooms, a hello with a name, and a room
  only one name may read.

- `cargo run -p sokkel-live --features postgres --example relay`: two
  servers' hubs joined through Postgres (`make db`, or `DATABASE_URL`).

Each takes `-- check` to run once, check what happened, and exit.

## Features and dependencies

| Feature | Default | What it adds |
|---|---|---|
| `axum` | yes | `socket`: the `Feed` trait and `Socket`, on axum's WebSocket |
| `postgres` | no | `postgres`: `PgRelay` on `LISTEN`/`NOTIFY`, its table and migration, on sqlx; logs through `tracing` |

The core, the `Relay` trait with it, needs `tokio` (its `sync` alone),
`serde` and `serde_json`.

## Not included

- **Relays other than Postgres**; a broker implements `Relay`.
- **Replay** after a sequence number; a reconnect gets the snapshot.
- **Server-sent events, long polling, binary frames, a client.**
