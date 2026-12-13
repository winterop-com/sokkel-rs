//! A chat server on axum: rooms as topics, a hello with a name, joining
//! and leaving rooms the server allows, and messages in the crate's
//! envelope.
//!
//! ```text
//! cargo run -p sokkel-live --example chat           # serve ws://127.0.0.1:8096/live
//! cargo run -p sokkel-live --example chat -- check  # two clients chat in-process, then exit
//! ```
//!
//! With the server running, a client such as `websocat` can talk to it:
//!
//! ```text
//! websocat ws://127.0.0.1:8096/live
//! {"kind":"hello","payload":{"name":"ada"}}
//! {"kind":"say","payload":{"room":"lobby","text":"hello"}}
//! {"kind":"join","payload":{"room":"kitchen"}}
//! ```
//!
//! Everyone is in the lobby. Any room can be joined except `staff`, which
//! only `admin` may read: the application decides who reads what.

use std::time::Duration;

use axum::Router;
use axum::extract::{State, WebSocketUpgrade};
use axum::response::Response;
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use sokkel_live::socket::{Feed, Refusal, Reply, Socket};
use sokkel_live::{Envelope, Hub, Outgoing};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

/// What the server sends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
enum Out {
    /// To the newcomer alone: who they are and the rooms they are in.
    Welcome { name: String, rooms: Vec<String> },
    /// In a room: someone said something.
    Said { by: String, text: String },
    /// In a room: someone came in.
    Joined { who: String },
    /// To the sender alone: what they asked for is not allowed.
    Refused { why: String },
}

/// What a client sends.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "payload", rename_all = "snake_case")]
enum In {
    Hello { name: String },
    Join { room: String },
    Leave { room: String },
    Say { room: String, text: String },
}

#[derive(Clone)]
struct Chat {
    hub: Hub<String, Out>,
}

impl Chat {
    /// Whether `name` may read `room`.
    fn may_read(name: &str, room: &str) -> bool {
        room != "staff" || name == "admin"
    }
}

impl Feed for Chat {
    type Topic = String;
    type Message = Out;
    type Caller = String;

    async fn authenticate(&self, hello: Option<&str>) -> Result<String, Refusal<Out>> {
        match hello.and_then(|h| serde_json::from_str(h).ok()) {
            Some(In::Hello { name }) if !name.trim().is_empty() => Ok(name.trim().to_owned()),
            _ => Err(Refusal::new().with_message(Out::Refused {
                why: "say hello with a name first".into(),
            })),
        }
    }

    async fn topics(&self, name: &String) -> Vec<String> {
        let mut rooms = vec!["lobby".to_owned()];
        if Chat::may_read(name, "staff") {
            rooms.push("staff".to_owned());
        }
        rooms
    }

    async fn snapshot(&self, name: &String) -> Vec<Out> {
        self.hub
            .publish(&"lobby".into(), Out::Joined { who: name.clone() });
        vec![Out::Welcome {
            name: name.clone(),
            rooms: self.topics(name).await,
        }]
    }

    async fn receive(&self, name: &String, text: &str) -> Reply<String, Out> {
        match serde_json::from_str(text) {
            Ok(In::Join { room }) if Chat::may_read(name, &room) => {
                self.hub.publish(&room, Out::Joined { who: name.clone() });
                Reply::none().join(room)
            }
            Ok(In::Join { room }) => Reply::none().send(Out::Refused {
                why: format!("{room} is not open to you"),
            }),
            Ok(In::Leave { room }) => Reply::none().leave(room),
            Ok(In::Say { room, text }) => {
                // Saying something in a room one may not read is refused too.
                if !Chat::may_read(name, &room) {
                    return Reply::none().send(Out::Refused {
                        why: format!("{room} is not open to you"),
                    });
                }
                self.hub.publish(
                    &room,
                    Out::Said {
                        by: name.clone(),
                        text,
                    },
                );
                Reply::none()
            }
            Ok(In::Hello { .. }) | Err(_) => Reply::none().send(Out::Refused {
                why: "not a message this server knows".into(),
            }),
        }
    }

    fn encode(&self, out: Outgoing<'_, String, Out>) -> Option<String> {
        out.to_json().ok()
    }
}

async fn live(State(chat): State<Chat>, ws: WebSocketUpgrade) -> Response {
    Socket::new(chat.hub.clone(), chat).upgrade(ws)
}

fn app() -> Router {
    let chat = Chat { hub: Hub::new(256) };
    Router::new().route("/live", get(live)).with_state(chat)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("check") {
        return check().await;
    }
    let listener = TcpListener::bind("127.0.0.1:8096").await?;
    println!("chat on ws://{}/live", listener.local_addr()?);
    axum::serve(listener, app()).await?;
    Ok(())
}

type Client =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn say(client: &mut Client, message: In) -> Result<(), Box<dyn std::error::Error>> {
    client
        .send(Message::text(serde_json::to_string(&message)?))
        .await?;
    Ok(())
}

/// The next envelope, skipping pings.
async fn hear(client: &mut Client) -> Result<Envelope<Out>, Box<dyn std::error::Error>> {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), client.next())
            .await?
            .ok_or("closed")??;
        if let Message::Text(text) = frame {
            return Ok(serde_json::from_str(&text)?);
        }
    }
}

/// Two people chat on a server in this process.
async fn check() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("ws://{}/live", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app()).await });

    let (mut ada, _) = tokio_tungstenite::connect_async(&url).await?;
    say(&mut ada, In::Hello { name: "ada".into() }).await?;
    let welcome = hear(&mut ada).await?;
    assert_eq!((welcome.topic, welcome.seq), (None, None));
    assert_eq!(
        welcome.message,
        Out::Welcome {
            name: "ada".into(),
            rooms: vec!["lobby".into()]
        }
    );
    // Ada hears herself arrive: the snapshot first, then the lobby.
    let joined = hear(&mut ada).await?;
    assert_eq!(joined.message, Out::Joined { who: "ada".into() });

    let (mut bo, _) = tokio_tungstenite::connect_async(&url).await?;
    say(&mut bo, In::Hello { name: "bo".into() }).await?;
    hear(&mut bo).await?;
    hear(&mut bo).await?;
    let arrived = hear(&mut ada).await?;
    assert_eq!(arrived.topic.as_deref(), Some("lobby"));
    assert_eq!(arrived.message, Out::Joined { who: "bo".into() });

    say(
        &mut bo,
        In::Say {
            room: "lobby".into(),
            text: "hi ada".into(),
        },
    )
    .await?;
    let said = hear(&mut ada).await?;
    assert_eq!(
        said.message,
        Out::Said {
            by: "bo".into(),
            text: "hi ada".into()
        }
    );
    // Bo hears it too, with the same number on the topic.
    let echo = hear(&mut bo).await?;
    assert_eq!(echo.seq, said.seq);

    // The staff room is not open to bo.
    say(
        &mut bo,
        In::Join {
            room: "staff".into(),
        },
    )
    .await?;
    assert!(matches!(hear(&mut bo).await?.message, Out::Refused { .. }));

    // A hello without a name is refused, and the socket closed with 1008.
    let (mut nobody, _) = tokio_tungstenite::connect_async(&url).await?;
    nobody.send(Message::text("{}")).await?;
    assert!(matches!(
        hear(&mut nobody).await?.message,
        Out::Refused { .. }
    ));
    match nobody.next().await {
        Some(Ok(Message::Close(Some(frame)))) => assert_eq!(u16::from(frame.code), 1008),
        other => return Err(format!("expected a close, got {other:?}").into()),
    }

    println!("chat: ok");
    Ok(())
}
