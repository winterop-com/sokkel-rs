//! The Overpass client against a local stand-in server: never the real
//! one.

#![cfg(feature = "fetch")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use sokkel_roads::BoundingBox;
use sokkel_roads::fetch::{FetchError, Overpass};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A server that answers each request with the next of `answers` (status
/// and body), repeating the last, and records the requests' heads.
async fn serve(answers: Vec<(u16, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/interpreter", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        let mut k = 0;
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            // The head, then the body by its length.
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                req.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&req).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if req.len() >= end + 4 + len || n == 0 {
                        break;
                    }
                }
            }
            log.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&req).to_string());
            let (status, body) = answers[k.min(answers.len() - 1)].clone();
            k += 1;
            let res = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(res.as_bytes()).await.unwrap();
        }
    });
    (url, seen)
}

const STREET: &str = r#"{"elements": [
    {"type": "way", "id": 1, "nodes": [1, 2], "tags": {"highway": "residential", "name": "Elm Street"}},
    {"type": "node", "id": 1, "lat": 50.0, "lon": 8.0},
    {"type": "node", "id": 2, "lat": 50.001, "lon": 8.0}
]}"#;

fn client(url: &str) -> Overpass {
    Overpass::with_client(
        reqwest::Client::new(),
        "sokkel-roads-test/0 (tests@example.org)",
    )
    .servers([url])
    .retries(3, Duration::from_millis(10))
    .timeout(Duration::from_secs(5))
}

#[tokio::test]
async fn an_area_is_fetched_naming_the_caller_after_failures() {
    let busy = r#"{"elements": [], "remark": "runtime error: Query timed out in \"query\" at line 2 after 180 seconds."}"#;
    let (url, seen) = serve(vec![
        (429, "{}".into()),
        (200, busy.into()),
        (200, STREET.into()),
    ])
    .await;
    let mut steps = Vec::new();
    let graph = client(&url)
        .fetch_area(BoundingBox::new(50.0, 8.0, 50.01, 8.01), |done, total| {
            steps.push((done, total))
        })
        .await
        .unwrap();
    assert_eq!((graph.node_count(), graph.segment_count()), (2, 1));
    assert_eq!(steps, [(0, 1), (1, 1)]);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "two failures, then the answer");
    let first = seen[0].to_lowercase();
    assert!(first.starts_with("post /api/interpreter"));
    let named = format!(
        "{}: sokkel-roads-test/0 (tests@example.org)",
        reqwest::header::USER_AGENT
    );
    assert!(first.contains(&named), "{first}");
    assert!(first.contains("data=%5bout%3ajson%5d"), "{first}");
}

#[tokio::test]
async fn a_tile_no_server_answers_fails_with_the_last_reason() {
    let (url, seen) = serve(vec![(504, "gateway timeout".into())]).await;
    let err = client(&url)
        .fetch_tile(BoundingBox::new(50.0, 8.0, 50.01, 8.01), 7)
        .await
        .unwrap_err();
    match err {
        FetchError::NoAnswer { tile, last } => {
            assert_eq!(tile, 7);
            assert!(last.contains("504"), "{last}");
        }
        other => panic!("{other}"),
    }
    assert_eq!(seen.lock().unwrap().len(), 3, "three rounds");
    let bad = client(&url)
        .fetch_tile(BoundingBox::new(2.0, 8.0, 1.0, 9.0), 0)
        .await;
    assert!(matches!(bad, Err(FetchError::BadArea)));
}

#[tokio::test]
async fn several_tiles_are_joined() {
    let (url, seen) = serve(vec![(200, STREET.into())]).await;
    let graph = client(&url)
        .tile_deg(0.005)
        .fetch_area(BoundingBox::new(50.0, 8.0, 50.01, 8.01), |_, _| {})
        .await
        .unwrap();
    assert_eq!(seen.lock().unwrap().len(), 4);
    assert_eq!(graph.segment_count(), 1);
}
