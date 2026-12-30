# sokkel-live

Live updates for web clients. The server pushes messages to the clients that
read a topic, as the messages occur, so the clients do not have to poll.

- A hub sends each message to all the subscribers of its topic, through bounded
  buffers.
- A JSON envelope carries the topic, a sequence number, a kind and a payload.
- With the `axum` feature, the crate serves a WebSocket connection. The
  application authenticates the hello, and decides which topics the caller may
  read. The caller then gets what is current, and then each change. The
  connection has heartbeats and close codes.
- A relay joins the hubs of several servers. With the `postgres` feature, there
  is a relay on Postgres `LISTEN`/`NOTIFY`.

Contents:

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

- **Topics** are any key that the application chooses (`Eq + Hash + Clone`): a
  string, the id of an account, an enum. A subscription reads one or more
  topics. It can join and leave topics later, and it unsubscribes when it is
  dropped.
- **Fan-out never waits.** Each subscriber holds up to the hub's capacity of
  messages (64 by default). If one more comes for a full buffer, the oldest is
  dropped. The next `recv` of the subscriber then says how many it missed
  (`RecvError::Missed`). Thus a slow phone never delays the request that
  published, or the other clients. It also never increases the memory that the
  server uses.
- **Numbered per topic.** Each message carries its number on its topic. The
  number is the same for every subscriber of the hub, so a client sees a gap.
- **Closing** the hub (or dropping its last handle) ends every subscription
  after it has read what it holds. A server that shuts down then waits
  for `Hub::drained`, so that each socket can send its close frame first.

## The wire format

Each message is one WebSocket text frame, a JSON object:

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
`#[serde(tag = "kind", content = "payload")]`. `Outgoing::to_json` adds
`topic` and `seq`. In TypeScript:

```ts
type Envelope<K extends string, P> = { topic: string | null; seq: number | null; kind: K; payload: P }
```

A client keeps the last `seq` per topic. If the next `seq` is not one more, the
client missed messages, and it reconnects for what is current. The format is a
recommendation. If an application has a format of its own, it writes each frame
in `Feed::encode`.

## WebSockets

The application implements `socket::Feed`:

| Method | What it decides |
|---|---|
| `authenticate` | Who the caller is, from the first text message (for example, a token); or a refusal |
| `topics` | Which topics that caller reads: the authorization is the application's |
| `snapshot` | What is current for the caller, sent before any change |
| `receive` | What to do with a later message: reply, join or leave topics, close |
| `recheck` | If the caller may still read, every `recheck_every` (off by default): unchanged, a new caller, or a refusal |
| `encode` | The text frame for a message |

`socket::Socket::new(hub, feed).upgrade(ws)` answers axum's
`WebSocketUpgrade`. A connection subscribes before it reads the snapshot, so it
does not lose messages that are published at that time. Nothing is replayed: a
client that reconnects gets the snapshot again.

The connection has these time limits:

- It pings every 30 seconds, and closes a client that is silent for two
  intervals.
- It waits 10 seconds for the hello.
- It waits 10 seconds for each write, then drops a client that has stopped
  reading.

A message from a client can have 64 KiB at most, and the connection of a larger
message ends. `Socket::max_message(bytes)` changes the limit. `upgrade` sets the
limit. A handler that calls `serve` does the upgrade: set `max_message_size` and
`max_frame_size` on its `WebSocketUpgrade`.

By default, a client that falls behind is closed with 1013. A client of a
snapshot and its changes cannot repair a gap. For messages that do not depend on
each other, `Behind::Skip` continues instead.

A connection keeps the caller that `authenticate` found. Thus, by default, it
continues after a sign-out or after the removal of a role.
`Socket::recheck_every(Some(d))` calls `Feed::recheck` every `d`, whether the
client sends anything or not:

- `Ok(None)` keeps the caller.
- `Ok(Some(caller))` replaces the caller. The topics are not asked again.
- A refusal sends its message and closes as a refused hello does, with 1008 by
  default (`Ended::Revoked`).

A recheck runs beside the connection, so a slow recheck does not delay published
messages. If a recheck still runs when the next is due, it is dropped, the
caller is kept, and the next recheck starts.

## Close codes

| Code | Reason | When |
|---|---|---|
| 1008 | `unauthorized` | The hello, or a recheck, was refused (a refusal may choose another code) |
| 1013 | `behind` | The client fell behind; reconnect for what is current |
| 1001 | `silent` | No answer to pings for two intervals |
| 1001 | `closing` | The hub was closed: the server is shutting down |

Codes 4000 to 4999 are the application's, for its refusals and replies.

## More than one server

A hub lives in one process. `Hub::relayed(capacity, relay)` joins it to the hubs
of the other servers through a `Relay`. A message published on any server then
reaches the subscribers on every server, once each. The hub that publishes the
message delivers it at once, and ignores it when the relay brings it back.

```rust
use sokkel_live::Hub;
use sokkel_live::postgres::{DEFAULT_CHANNEL, MIGRATOR, PgRelay};

MIGRATOR.run(&pool).await?; // the relay's table, beside the application's
let relay = PgRelay::connect(&pool, DEFAULT_CHANNEL).await?;
let hub: Hub<String, Message> = Hub::relayed(64, relay);
```

- **Swappable.** `Relay` sends a frame (a JSON text) with `send`, and `start`
  delivers what arrives to an `Inbox`. `PgRelay` is the relay that the crate
  has. A message broker can implement the same trait.
- **JSON between processes.** The topics and messages of a relayed hub must be
  `Serialize` and `Deserialize`. `Hub::new` needs neither.
- **Numbered per process.** Each hub numbers what it delivers, so the same
  message may have different numbers on two servers. A client that reconnects,
  to any server, starts again from the snapshot.
- **A lost connection closes its clients.** A dropped `LISTEN` connection is
  made again, but messages sent in the meantime do not reach that server. When
  it listens again, the relay tells the hub (`Inbox::lost`). Every subscriber
  there misses a message, and its connection closes with `behind`. The client
  then reconnects for what is current.
- **Only what another server watches.** A relay sends a message only when the
  hub of another server has a subscriber to its topic.
  - Each relay keeps the topics of its hub in a table and notifies the changes.
    If nobody else watches a message, the relay holds it for two seconds, in
    case a subscriber on another server has just come.
  - Every server on a channel must run release 0.3.0 or later, so upgrade them
    all at once. An older server never says what it watches, and the newer
    servers send it nothing.
  - A relay of your own that wraps `PgRelay` must pass on `send_on`, `watch` and
    `unwatch`. The last two have no default, so the compiler tells you if they
    are missing.
- **Lost messages are told.** If a relay could not send messages (its queue of
  4096 is full, or a send failed), the other servers lose them. The relay
  notifies this at most every five seconds, and names their topics. The
  subscribers of those topics on the other servers are told as for a lost
  connection. A client that must not miss a change must still ask for what is
  current from time to time.
- **Postgres specifics.** There is one channel, and the application chooses its
  name.
  - If a message is larger than `NOTIFY`'s 8000 bytes, the relay stores it in an
    unlogged table and notifies its id. Rows are deleted after a minute. If a
    server cannot read the row, its subscribers are told as for a lost
    connection.
  - Messages that are queued while a send runs go in one transaction, with
    `synchronous_commit` off. The reason is that Postgres commits transactions
    that notify one at a time, under one lock for the whole server.
  - A few hundred messages a second is far within that limit. The module
    documentation says where the limit is.

## Examples

- `cargo run -p sokkel-live --example ticker`: prices sent to all watchers in
  one process. One of the watchers is too slow.
- `cargo run -p sokkel-live --example chat`: a chat server on axum at
  `ws://127.0.0.1:8096/live`. It has rooms, a hello with a name, and a room that
  only one name may read.
- `cargo run -p sokkel-live --features postgres --example relay`: the hubs of
  two servers joined through Postgres (`make db`, or `DATABASE_URL`).

With `-- check`, each example runs once, checks what happened, and exits.

## Features and dependencies

| Feature | Default | What it adds |
|---|---|---|
| `axum` | yes | `socket`: the `Feed` trait and `Socket`, on axum's WebSocket |
| `postgres` | no | `postgres`: `PgRelay` on `LISTEN`/`NOTIFY`, its table and migration, on sqlx; logs through `tracing` |

The core, which includes the `Relay` trait, needs `tokio` (its `sync` alone),
`serde` and `serde_json`.

## Not included

- **Relays other than Postgres**; a broker implements `Relay`.
- **Replay** after a sequence number; a reconnect gets the snapshot.
- **Server-sent events, long polling, binary frames, a client.**
