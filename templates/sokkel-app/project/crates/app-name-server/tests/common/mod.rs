//! A test client over the whole app, on a fresh database per test.

#![allow(dead_code)]

use app_name_server::{AppState, app, app_serving, migrate};
use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

/// An answer: its status, headers and JSON body (`Null` when it has none).
pub struct Answer {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

pub struct Client {
    pub app: Router,
    pub db: PgPool,
}

impl Client {
    /// The app over `db`, migrated.
    pub async fn new(db: PgPool) -> Client {
        migrate(&db).await.expect("the migrations run");
        Client {
            app: app(AppState::new(db.clone())),
            db,
        }
    }

    /// The app over `db`, migrated, looking an open feed's session up again
    /// every `every`.
    pub async fn rechecking(db: PgPool, every: std::time::Duration) -> Client {
        migrate(&db).await.expect("the migrations run");
        let mut state = AppState::new(db.clone());
        state.recheck_feeds = every;
        Client { app: app(state), db }
    }

    /// The app over `db`, migrated, serving `apps` as the web app.
    pub async fn serving(db: PgPool, apps: sokkel_webapps::WebApps) -> Client {
        migrate(&db).await.expect("the migrations run");
        Client {
            app: app_serving(AppState::new(db.clone()), apps),
            db,
        }
    }

    pub async fn call(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Answer {
        let bearer = token.map(|t| format!("Bearer {t}"));
        let headers: Vec<(&str, &str)> = bearer
            .as_deref()
            .map(|b| ("authorization", b))
            .into_iter()
            .collect();
        self.call_with(method, path, &headers, body).await
    }

    /// A request with these headers, as a browser would send them.
    pub async fn call_with(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Answer {
        let mut req = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let req = match body {
            Some(b) => req
                .header("content-type", "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .expect("a request");
        let res = self.app.clone().oneshot(req).await.expect("a response");
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.expect("a body").to_bytes();
        Answer {
            status,
            headers,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        }
    }

    pub async fn get(&self, path: &str, token: Option<&str>) -> Answer {
        self.call(Method::GET, path, token, None).await
    }

    pub async fn post(&self, path: &str, token: Option<&str>, body: Value) -> Answer {
        self.call(Method::POST, path, token, Some(body)).await
    }

    /// Sign up `name`@example.org and return the session's token.
    pub async fn sign_up(&self, name: &str) -> String {
        let answer = self
            .post(
                "/api/auth/sign-up",
                None,
                json!({ "email": format!("{name}@example.org"), "password": "a long enough password" }),
            )
            .await;
        assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
        answer.body["token"]
            .as_str()
            .expect("a token")
            .to_owned()
    }
}
