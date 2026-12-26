//! The stop of the server, on the real binary: SIGTERM and Ctrl-C both
//! start it, the open live feeds close, and `server.stop_seconds` limits
//! it.

// Tests may unwrap and panic: a panic is how a test fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// The signals are those of Unix.
#![cfg(unix)]

mod common;

use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use common::Client;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sqlx::{ConnectOptions, PgPool};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

/// The server as a process of its own. A test that fails does not leave
/// it: the drop ends it.
struct Server {
    child: Child,
    addr: String,
}

impl Server {
    /// `app-name serve` on the database of `db` and on a free port, with
    /// these settings and no others.
    async fn start(db: &PgPool, stop_seconds: &str) -> Server {
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = free.local_addr().unwrap().to_string();
        drop(free);
        // This directory has no `.env`, no config file and no secrets.
        let dir = env!("CARGO_TARGET_TMPDIR");
        let child = Command::new(env!("CARGO_BIN_EXE_app-name"))
            .arg("serve")
            .current_dir(dir)
            .env_clear()
            .env("DATABASE_URL", db.connect_options().to_url_lossy().as_str())
            .env("APP_NAME_SECRETS_DIR", format!("{dir}/no-secrets"))
            .env("APP_NAME_SERVER__LISTEN", &addr)
            .env("APP_NAME_SERVER__STOP_SECONDS", stop_seconds)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let server = Server { child, addr };
        let waited = Instant::now();
        while TcpStream::connect(&server.addr).await.is_err() {
            assert!(
                waited.elapsed() < Duration::from_secs(60),
                "the server did not start"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        server
    }

    /// Send the server a signal, as `kill` does.
    fn signal(&self, name: &str) {
        let sent = Command::new("kill")
            .arg(format!("-{name}"))
            .arg(self.child.id().to_string())
            .status()
            .unwrap();
        assert!(sent.success());
    }

    /// How the server ended, or `None` when it still runs after `limit`.
    async fn ended(&mut self, limit: Duration) -> Option<ExitStatus> {
        let waited = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status);
            }
            if waited.elapsed() > limit {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[sqlx::test(migrations = false)]
async fn sigterm_closes_the_open_feeds_and_ends_the_server_with_success(db: PgPool) {
    let token = Client::new(db.clone()).await.sign_up("ada").await;
    let mut server = Server::start(&db, "25").await;
    let url = format!("ws://{}/api/live", server.addr);
    let (mut feed, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let hello = json!({ "type": "auth", "token": token }).to_string();
    feed.send(Message::text(hello)).await.unwrap();
    let Some(Ok(Message::Text(ready))) = feed.next().await else {
        panic!("the feed did not answer");
    };
    assert_eq!(
        serde_json::from_str::<Value>(&ready).unwrap()["type"],
        "ready"
    );

    server.signal("TERM");

    // The feed closes with 1001, so the app connects to the next server.
    let closed = loop {
        let frame = tokio::time::timeout(Duration::from_secs(10), feed.next())
            .await
            .expect("the feed did not close");
        match frame {
            Some(Ok(Message::Close(close))) => break close.map(|c| c.code),
            Some(Ok(_)) => {}
            Some(Err(_)) | None => break None,
        }
    };
    assert_eq!(closed, Some(CloseCode::Away));
    let status = server.ended(Duration::from_secs(20)).await;
    assert!(
        status.is_some_and(|s| s.success()),
        "the server ended with {status:?}"
    );
}

#[sqlx::test(migrations = false)]
async fn a_connection_that_stays_open_does_not_hold_the_stop_past_its_limit(db: PgPool) {
    let mut server = Server::start(&db, "1").await;
    // A client that sends a part of a request and then nothing more.
    let mut slow = TcpStream::connect(&server.addr).await.unwrap();
    slow.write_all(b"GET /api/health HTTP/1.1\r\nHost: ")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Ctrl-C.
    server.signal("INT");

    let status = server.ended(Duration::from_secs(15)).await;
    assert!(
        status.is_some_and(|s| s.success()),
        "the server ended with {status:?}"
    );
    drop(slow);
}
