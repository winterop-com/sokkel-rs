//! Problems as axum sends them: the status, the content type, the body,
//! the rejections of the extractors, and the cause logged but not sent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::{FromRequest, FromRequestParts, Path};
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use http_body_util::BodyExt;
use serde::Deserialize;
use serde_json::{Value, json};
use sokkel_problems::{FieldError, Problem};
use tower::ServiceExt;

#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(Problem))]
struct Json<T>(T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(Problem))]
struct Q<T>(T);

#[derive(Deserialize)]
struct Body1 {
    #[allow(dead_code)]
    n: u32,
}

#[derive(Deserialize)]
struct Page {
    #[allow(dead_code)]
    page: u32,
}

async fn read(response: Response) -> (StatusCode, String, Value) {
    let status = response.status();
    let content_type = response.headers()["content-type"]
        .to_str()
        .unwrap()
        .to_owned();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        content_type,
        serde_json::from_slice(&bytes).unwrap(),
    )
}

fn app() -> Router {
    Router::new()
        .route("/body", post(|Json(_): Json<Body1>| async { "ok" }))
        .route("/query", get(|Q(_): Q<Page>| async { "ok" }))
        .route(
            "/path/{id}",
            get(
                |path: Result<Path<u32>, axum::extract::rejection::PathRejection>| async move {
                    path.map(|_| "ok").map_err(Problem::from)
                },
            ),
        )
}

async fn call(request: Request<Body>) -> (StatusCode, String, Value) {
    read(app().oneshot(request).await.unwrap()).await
}

#[tokio::test]
async fn a_problem_is_sent_as_problem_json() {
    let problem = Problem::conflict("email_taken", "That email already has an account.")
        .with_instance("/accounts")
        .with_errors([FieldError::new("#/email", "Taken.").with_code("email_taken")]);
    let (status, content_type, body) = read(problem.into_response()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(content_type, "application/problem+json");
    assert_eq!(
        body,
        json!({
            "type": "about:blank",
            "title": "Conflict",
            "status": 409,
            "detail": "That email already has an account.",
            "code": "email_taken",
            "instance": "/accounts",
            "errors": [{"pointer": "#/email", "detail": "Taken.", "code": "email_taken"}],
        })
    );
    let back: Problem = serde_json::from_value(body).unwrap();
    assert_eq!(back.title(), "Conflict");
    assert_eq!(back.errors()[0].code.as_deref(), Some("email_taken"));
}

#[tokio::test]
async fn a_type_and_title_of_its_own_are_sent() {
    let problem = Problem::bad_request("out_of_credit", "Your balance is 30.")
        .with_type("https://example.com/problems/out-of-credit")
        .with_title("Not enough credit");
    let (_, _, body) = read(problem.into_response()).await;
    assert_eq!(body["type"], "https://example.com/problems/out-of-credit");
    assert_eq!(body["title"], "Not enough credit");
    let back: Problem = serde_json::from_value(body).unwrap();
    assert_eq!(
        back.type_uri(),
        "https://example.com/problems/out-of-credit"
    );
}

#[tokio::test]
async fn unreadable_requests_are_problems() {
    let (status, content_type, body) = call(
        Request::post("/body")
            .header("content-type", "application/json")
            .body(Body::from("{"))
            .unwrap(),
    )
    .await;
    assert_eq!(
        (status, content_type.as_str()),
        (StatusCode::BAD_REQUEST, "application/problem+json")
    );
    assert_eq!(body["code"], "bad_request");

    let (status, _, body) = call(Request::post("/body").body(Body::from("{}")).unwrap()).await;
    assert_eq!(
        (status, &body["code"]),
        (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            &json!("unsupported_media_type")
        )
    );

    let (status, _, body) = call(
        Request::post("/body")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"n": "one"}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!("unprocessable"))
    );

    let (status, _, body) = call(
        Request::get("/query?page=first")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::BAD_REQUEST, &json!("bad_request"))
    );
    assert!(body["detail"].as_str().unwrap().contains("page"), "{body}");

    let (status, _, body) = call(Request::get("/path/seven").body(Body::empty()).unwrap()).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::BAD_REQUEST, &json!("bad_request"))
    );
}

/// A writer the log goes to, for the test to read.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_server_error_logs_its_cause_and_sends_none_of_it() {
    let log = Captured::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    let response = tracing::subscriber::with_default(subscriber, || {
        Problem::internal()
            .with_cause(std::io::Error::other("password=hunter2 rejected"))
            .into_response()
    });
    let (status, _, body) = read(response).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["detail"], "Something went wrong on our side.");
    assert!(!body.to_string().contains("hunter2"), "{body}");
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("ERROR"), "{logged}");
    assert!(logged.contains("hunter2"), "{logged}");
    assert!(logged.contains("code=\"internal\""), "{logged}");

    // Logged where it happened, it is not logged again when answered.
    let log = Captured::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        Problem::internal()
            .with_cause("the queue is full")
            .log_now()
            .into_response()
    });
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert_eq!(logged.matches("the queue is full").count(), 1, "{logged}");

    // A client error is not logged.
    let log = Captured::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || Problem::forbidden().into_response());
    assert!(log.0.lock().unwrap().is_empty());
}

#[test]
fn a_problem_is_an_error_with_its_cause_as_source() {
    use std::error::Error;
    let problem = Problem::internal().with_cause("disk full");
    assert_eq!(
        problem.source().map(ToString::to_string),
        Some("disk full".to_owned())
    );
    assert!(Problem::forbidden().source().is_none());
    let unknown: Result<Problem, _> = serde_json::from_value(json!({"status": 99, "code": "x"}));
    assert!(unknown.is_err(), "a status must be one");
    let bare: Problem =
        serde_json::from_value(json!({"status": 404, "code": "not_found"})).unwrap();
    assert_eq!(
        (bare.type_uri(), bare.title(), bare.detail()),
        ("about:blank", "Not Found", "")
    );
}

#[test]
fn a_problem_is_small_enough_to_return() {
    // `Result<T, Problem>` is every handler's return type: clippy's
    // `result_large_err` warns past 128 bytes.
    assert!(
        std::mem::size_of::<Problem>() <= 64,
        "{}",
        std::mem::size_of::<Problem>()
    );
}
