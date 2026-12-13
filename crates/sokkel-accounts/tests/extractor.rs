//! The `SignedIn` extractor on a router, with an authenticator that knows
//! one token: bearer tokens, cookies, and the problems it answers with.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::get;
use http_body_util::BodyExt;
use sokkel_accounts::axum::{Authenticator, SignedIn};
use sokkel_problems::Problem;
use tower::ServiceExt;

/// Knows the token `good`, and fails on `broken`.
#[derive(Clone)]
struct OneToken {
    cookie: Option<&'static str>,
}

impl Authenticator for OneToken {
    type Account = &'static str;

    async fn authenticate(&self, token: &str) -> Result<Option<&'static str>, Problem> {
        match token {
            "good" => Ok(Some("ada")),
            "broken" => Err(Problem::internal().with_cause("the store is away")),
            _ => Ok(None),
        }
    }

    fn cookie_name(&self) -> Option<&str> {
        self.cookie
    }
}

async fn whoami(signed_in: SignedIn<&'static str>) -> String {
    format!("{} {}", signed_in.account, signed_in.token().as_str())
}

fn app(cookie: Option<&'static str>) -> Router {
    Router::new()
        .route("/whoami", get(whoami))
        .with_state(OneToken { cookie })
}

async fn call(app: Router, headers: &[(header::HeaderName, &str)]) -> (StatusCode, String, String) {
    let mut request = Request::get("/whoami");
    for (name, value) in headers {
        request = request.header(name, *value);
    }
    let response = app
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let kind = response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, kind, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn a_bearer_token_signs_the_request_in() {
    let (status, _, body) = call(app(None), &[(header::AUTHORIZATION, "Bearer good")]).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "ada good"));
}

#[tokio::test]
async fn no_token_or_an_unknown_one_is_unauthorized() {
    for headers in [
        vec![],
        vec![(header::AUTHORIZATION, "Bearer nope")],
        vec![(header::AUTHORIZATION, "Basic Z29vZA==")],
        vec![(header::COOKIE, "session=good")],
    ] {
        let (status, kind, body) = call(app(None), &headers).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{headers:?}");
        assert_eq!(kind, "application/problem+json");
        let problem: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(problem["code"], "unauthorized");
    }
}

#[tokio::test]
async fn a_cookie_is_read_when_the_state_names_it() {
    let (status, _, body) = call(
        app(Some("session")),
        &[(header::COOKIE, "theme=dark; session=good")],
    )
    .await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "ada good"));
}

#[tokio::test]
async fn a_bearer_token_comes_before_the_cookie() {
    let (status, _, _) = call(
        app(Some("session")),
        &[
            (header::AUTHORIZATION, "Bearer nope"),
            (header::COOKIE, "session=good"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_failing_authenticator_is_a_server_error() {
    let (status, _, body) = call(app(None), &[(header::AUTHORIZATION, "Bearer broken")]).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!body.contains("the store is away"), "the cause is not sent");
}
