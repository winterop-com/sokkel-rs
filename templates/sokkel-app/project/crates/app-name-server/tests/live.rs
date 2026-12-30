//! The live feed over a real socket: the token first, `ready`, then each
//! note the account writes; a wrong token is refused and the socket
//! closed, and so is a feed whose session ends.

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
async fn a_feed_closes_once_its_session_is_signed_out(db: PgPool) {
    let c = Client::rechecking(db, Duration::from_millis(100)).await;
    let url = serve(&c).await;
    let ada = c.sign_up("ada").await;
    let bo = c.sign_up("bo").await;
    let mut ada_feed = open(&url, &ada).await;
    assert_eq!(next(&mut ada_feed).await.unwrap()["type"], "ready");
    let mut bo_feed = open(&url, &bo).await;
    assert_eq!(next(&mut bo_feed).await.unwrap()["type"], "ready");

    let out = c.post("/api/auth/sign-out", Some(&ada), json!({})).await;
    assert!(out.status.is_success(), "{}", out.body);

    let refused = next(&mut ada_feed).await.unwrap();
    assert_eq!(refused["code"], "unauthorized");
    assert_eq!(next(&mut ada_feed).await, Err(Some(CloseCode::Policy)));

    // Bo is still signed in: his feed stays open through the same looks.
    c.post("/api/notes", Some(&bo), json!({ "title": "Still here" }))
        .await;
    assert_eq!(next(&mut bo_feed).await.unwrap()["note"]["title"], "Still here");
}

#[sqlx::test(migrations = false)]
async fn an_open_feed_keeps_no_idle_session_alive(db: PgPool) {
    let c = Client::rechecking(db, Duration::from_millis(100)).await;
    let url = serve(&c).await;
    let ada = c.sign_up("ada").await;
    let mut feed = open(&url, &ada).await;
    assert_eq!(next(&mut feed).await.unwrap()["type"], "ready");

    // Unused for a day: many looks later it still is.
    sqlx::query("update sokkel_account_sessions set last_used_at = now() - interval '1 day'")
        .execute(&c.db)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let untouched: bool = sqlx::query_scalar(
        "select last_used_at < now() - interval '23 hours' from sokkel_account_sessions",
    )
    .fetch_one(&c.db)
    .await
    .unwrap();
    assert!(untouched);

    // Past the idle time, the feed closes though it was open throughout.
    sqlx::query("update sokkel_account_sessions set last_used_at = now() - interval '31 days'")
        .execute(&c.db)
        .await
        .unwrap();
    assert_eq!(next(&mut feed).await.unwrap()["code"], "unauthorized");
    assert_eq!(next(&mut feed).await, Err(Some(CloseCode::Policy)));
}

/// Sign up `name` as the web app, and the cookie its session is in.
async fn web_sign_up(c: &Client, name: &str) -> String {
    let answer = c
        .call_with(
            axum::http::Method::POST,
            "/api/auth/sign-up",
            &[("x-client", "app"), ("sec-fetch-site", "same-origin")],
            Some(json!({ "email": format!("{name}@example.org"), "password": "a long enough password" })),
        )
        .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    let set = answer.headers["set-cookie"].to_str().unwrap();
    set.split_once(';').unwrap().0.to_owned()
}

/// Open the feed as the web app on the page at `origin`, with `cookie`,
/// and send an `auth` without a token.
async fn open_with_cookie(
    url: &str,
    origin: &str,
    cookie: &str,
) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let mut request = format!("{url}?client=app").into_client_request().unwrap();
    let host = request.uri().authority().unwrap().as_str().to_owned();
    let origin = origin.replace("{host}", &host);
    request.headers_mut().insert("origin", origin.parse().unwrap());
    request.headers_mut().insert("cookie", cookie.parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await?;
    socket
        .send(Message::text(json!({ "type": "auth" }).to_string()))
        .await
        .unwrap();
    Ok(socket)
}

#[sqlx::test(migrations = false)]
async fn a_web_app_opens_its_feed_with_its_cookie_from_its_own_host(db: PgPool) {
    let c = Client::new(db).await;
    let url = serve(&c).await;
    let cookie = web_sign_up(&c, "ada").await;

    let mut feed = open_with_cookie(&url, "http://{host}", &cookie).await.unwrap();
    assert_eq!(next(&mut feed).await.unwrap()["type"], "ready");

    // A page on another host cannot open it: the handshake is refused.
    let elsewhere = open_with_cookie(&url, "http://elsewhere.example", &cookie).await;
    match elsewhere {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        other => panic!("expected a refused handshake, got {:?}", other.map(|_| ())),
    }
}

#[sqlx::test(migrations = false)]
async fn the_feed_is_a_websocket(db: PgPool) {
    let c = Client::new(db).await;
    let answer = c.get("/api/live", None).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["code"], "bad_request");
}

#[sqlx::test(migrations = false)]
async fn a_database_that_does_not_answer_refuses_no_token(db: PgPool) {
    let c = Client::new(db).await;
    let url = serve(&c).await;
    let ada = c.sign_up("ada").await;

    // The token is good, but nothing can look it up: no `unauthorized`,
    // which would stop the app, only a close to try again after.
    c.db.close().await;
    let mut feed = open(&url, &ada).await;
    assert_eq!(next(&mut feed).await, Err(Some(CloseCode::Again)));
}
