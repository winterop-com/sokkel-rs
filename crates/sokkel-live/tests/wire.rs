//! The text on the wire, from `tests/data/wire.json`. The tests of the
//! TypeScript client read the same file (`web/packages/sokkel-api`,
//! `src/live.wire.test.ts`). Thus the two sides cannot move apart unseen.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde::{Deserialize, Serialize};
use sokkel_live::socket::Close;
use sokkel_live::{Delivery, Envelope, Outgoing};

#[derive(Deserialize)]
struct Wire {
    client: Vec<Sent>,
    server: Vec<Frame>,
    gap: Frame,
    refused: Frame,
    closes: Vec<Closed>,
}

#[derive(Deserialize)]
struct Sent {
    name: String,
    text: String,
}

#[derive(Deserialize)]
struct Frame {
    name: String,
    topic: Option<String>,
    seq: Option<u64>,
    text: String,
}

#[derive(Deserialize)]
struct Closed {
    name: String,
    code: u16,
    reason: String,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
enum ServerMessage {
    Ready { account_id: String },
    Said { by: String, text: String },
    Emptied,
    Error { code: String, message: String },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
enum ClientMessage {
    Auth { token: String },
    Join { topic: String },
    Leave { topic: String },
    Ping,
}

fn wire() -> Wire {
    serde_json::from_str(include_str!("data/wire.json")).unwrap()
}

#[test]
fn the_server_writes_each_message_as_the_client_reads_it() {
    let wire = wire();
    for frame in wire.server.iter().chain([&wire.gap, &wire.refused]) {
        let read: Envelope<ServerMessage> = serde_json::from_str(&frame.text).unwrap();
        assert_eq!(read.topic, frame.topic, "{}", frame.name);
        assert_eq!(read.seq, frame.seq, "{}", frame.name);
        let text = match (read.topic, read.seq) {
            (Some(topic), Some(seq)) => Outgoing::Published(&Delivery {
                topic,
                seq,
                message: read.message,
            })
            .to_json(),
            (None, None) => Outgoing::<String, _>::Direct(&read.message).to_json(),
            other => panic!("{}: {other:?}", frame.name),
        };
        assert_eq!(text.unwrap(), frame.text, "{}", frame.name);
    }
}

#[test]
fn the_server_reads_each_message_as_the_client_writes_it() {
    let read: Vec<ClientMessage> = wire()
        .client
        .iter()
        .map(|sent| {
            serde_json::from_str(&sent.text)
                .unwrap_or_else(|error| panic!("{}: {error}", sent.name))
        })
        .collect();
    let topic = || "room:lobby".to_owned();
    assert_eq!(
        read,
        [
            ClientMessage::Auth {
                token: "secret".into()
            },
            ClientMessage::Join { topic: topic() },
            ClientMessage::Leave { topic: topic() },
            ClientMessage::Ping,
        ]
    );
}

#[test]
fn the_closes_have_the_codes_that_the_client_knows() {
    let ours = [
        ("normal", Close::NORMAL),
        ("closing", Close::CLOSING),
        ("silent", Close::SILENT),
        ("unauthorized", Close::UNAUTHORIZED),
        ("behind", Close::BEHIND),
    ];
    let shared = wire().closes;
    assert_eq!(shared.len(), ours.len());
    for (close, (name, own)) in shared.iter().zip(ours) {
        assert_eq!(close.name, name);
        assert_eq!(
            (close.code, close.reason.as_str()),
            (own.code, &*own.reason),
            "{name}"
        );
    }
}
