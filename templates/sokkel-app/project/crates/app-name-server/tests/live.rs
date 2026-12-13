//! The live feed over a real socket: the token first, `ready`, then each
//! note the account writes; a wrong token is refused and the socket
//! closed.

// Tests may unwrap and panic: a panic is how a test fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::Client;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The app served on a port of its own, and the live feed's address.
async fn serve(c: &Client) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/api/live", listener.local_addr().unwrap());
    let app = c.app.clone();
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

/// Open the feed and send `token` first.
async fn open(url: &str, token: &str) -> Socket {
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let hello = json!({ "type": "auth", "token": token }).to_string();
    socket.send(Message::text(hello)).await.unwrap();
    socket
}

/// The next frame that is not a ping: a message's JSON, or the close.
async fn next(socket: &mut Socket) -> Result<Value, Option<CloseCode>> {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("an answer within 5 seconds");
        match frame {
            Some(Ok(Message::Text(text))) => return Ok(serde_json::from_str(&text).unwrap()),
            Some(Ok(Message::Close(close))) => return Err(close.map(|c| c.code)),
            Some(Ok(_)) => {}
            Some(Err(_)) | None => return Err(None),
        }
    }
}

#[sqlx::test(migrations = false)]
async fn a_note_reaches_its_authors_open_feeds(db: PgPool) {
    let c = Client::new(db).await;
    let url = serve(&c).await;
    let ada = c.sign_up("ada").await;
    let bo = c.sign_up("bo").await;
    let me = c.get("/api/me", Some(&ada)).await;

    let mut ada_feed = open(&url, &ada).await;
    let ready = next(&mut ada_feed).await.unwrap();
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["account_id"], me.body["id"]);
    let mut bo_feed = open(&url, &bo).await;
    assert_eq!(next(&mut bo_feed).await.unwrap()["type"], "ready");

    let written = c
        .post("/api/notes", Some(&ada), json!({ "title": "Live" }))
        .await;
    assert_eq!(written.status, StatusCode::CREATED, "{}", written.body);

    let heard = next(&mut ada_feed).await.unwrap();
    assert_eq!(heard["type"], "note");
    assert_eq!(heard["note"], written.body);

    // Bo's feed hears nothing of Ada's note: what comes next is his own.
    c.post("/api/notes", Some(&bo), json!({ "title": "Bo's" }))
        .await;
    assert_eq!(next(&mut bo_feed).await.unwrap()["note"]["title"], "Bo's");
}

#[sqlx::test(migrations = false)]
async fn a_wrong_token_is_refused_and_closed(db: PgPool) {
    let c = Client::new(db).await;
    let url = serve(&c).await;

    let mut feed = open(&url, "not a token").await;
    let refused = next(&mut feed).await.unwrap();
    assert_eq!(refused["type"], "error");
    assert_eq!(refused["code"], "unauthorized");
    assert_eq!(next(&mut feed).await, Err(Some(CloseCode::Policy)));
}

#[sqlx::test(migrations = false)]
async fn the_feed_is_a_websocket(db: PgPool) {
    let c = Client::new(db).await;
    let answer = c.get("/api/live", None).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["code"], "bad_request");
}
