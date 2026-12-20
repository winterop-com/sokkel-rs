//! Exchanging a session for an access token on the service that keeps the
//! accounts, each test on a fresh database, and the token checked as
//! another service would.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::post;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sokkel_accounts::access::{Issuer, SigningKey, Subject, Verifier, VerifyError};
use sokkel_accounts::axum::{Authenticator, Exchange, ExchangeResponse, exchange};
use sokkel_accounts::postgres::{Accounts, Caller, MIGRATOR, NewSession};
use sokkel_accounts::{Role, RoleSet};
use sokkel_problems::Problem;
use sqlx::PgPool;
use tower::ServiceExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Access {
    Member,
    Admin,
}

impl Role for Access {
    const ALL: &'static [Access] = &[Access::Member, Access::Admin];

    fn name(self) -> &'static str {
        match self {
            Access::Member => "member",
            Access::Admin => "admin",
        }
    }
}

const ISSUER: &str = "https://accounts.example.org";

fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32]).unwrap()
}

/// The central service: sessions in Postgres, and tokens for its own
/// audience too, so a request may come signed in by either.
#[derive(Clone)]
struct Central {
    accounts: Accounts<Access>,
    issuer: Arc<Issuer>,
    verifier: Arc<Verifier>,
}

impl Authenticator for Central {
    type Account = Caller<Access>;

    async fn authenticate(&self, token: &str) -> Result<Option<Caller<Access>>, Problem> {
        Ok(self.accounts.authenticate(token).await?)
    }

    fn cookie_name(&self) -> Option<&str> {
        Some("session")
    }

    fn access_token(&self, token: &str) -> Option<Result<Caller<Access>, VerifyError>> {
        Some(self.verifier.verify::<Access>(token).map(Caller::from))
    }
}

impl Exchange for Central {
    type Role = Access;

    fn issuer(&self) -> &Issuer {
        &self.issuer
    }

    async fn subject(&self, caller: &Caller<Access>) -> Result<Option<Subject<Access>>, Problem> {
        let account = self.accounts.account(caller.account).await?;
        Ok(account.map(|a| Subject::from(a).with_name("Ada Lovelace")))
    }
}

fn central(pool: PgPool) -> (Router, Accounts<Access>) {
    let accounts = Accounts::<Access>::new(pool);
    let state = Central {
        accounts: accounts.clone(),
        issuer: Arc::new(Issuer::new(
            key(),
            ISSUER,
            ["orders-eu", "orders-us", "accounts"],
        )),
        verifier: Arc::new(Verifier::new(ISSUER, "accounts").with_key(key().public_key())),
    };
    let router = Router::new()
        .route("/access-token", post(exchange::<Central>))
        .with_state(state);
    (router, accounts)
}

async fn ada(accounts: &Accounts<Access>) -> NewSession<Access> {
    accounts
        .sign_up(
            "Ada@Example.org",
            "correct horse battery",
            RoleSet::new([Access::Member]),
            "Laptop",
        )
        .await
        .unwrap()
}

async fn post_exchange(
    app: Router,
    headers: &[(header::HeaderName, String)],
    body: &str,
) -> (StatusCode, Value) {
    let mut request =
        Request::post("/access-token").header(header::CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let response = app
        .oneshot(request.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn bearer(token: &str) -> Vec<(header::HeaderName, String)> {
    vec![(header::AUTHORIZATION, format!("Bearer {token}"))]
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_session_gives_a_token_another_service_verifies(pool: PgPool) {
    let (app, accounts) = central(pool);
    let new = ada(&accounts).await;

    let (status, body) = post_exchange(
        app,
        &bearer(new.token.as_str()),
        &json!({"audience": "orders-eu"}).to_string(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answer: ExchangeResponse = serde_json::from_value(body).unwrap();
    assert_eq!(
        (answer.token_type.as_str(), answer.expires_in),
        ("Bearer", 300)
    );

    // The regional service: the public key, no database.
    let orders = Verifier::new(ISSUER, "orders-eu").with_key(key().public_key());
    let claims = orders.verify::<Access>(&answer.access_token).unwrap();
    assert_eq!(claims.account, new.account.id());
    assert_eq!(claims.email.as_str(), "Ada@Example.org");
    assert_eq!(claims.name.as_deref(), Some("Ada Lovelace"));
    assert_eq!(claims.roles, RoleSet::new([Access::Member]));
    let other = Verifier::new(ISSUER, "orders-us").with_key(key().public_key());
    assert_eq!(
        other.verify::<Access>(&answer.access_token),
        Err(VerifyError::Audience)
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_session_cookie_gives_a_token_for_the_minutes_asked(pool: PgPool) {
    let (app, accounts) = central(pool);
    let new = ada(&accounts).await;
    let cookie = vec![(header::COOKIE, format!("session={}", new.token.as_str()))];

    let (status, body) = post_exchange(
        app.clone(),
        &cookie,
        &json!({"audience": "orders-us", "minutes": 15}).to_string(),
    )
    .await;
    assert_eq!(
        (status, body["expires_in"].as_u64()),
        (StatusCode::OK, Some(900))
    );

    for minutes in [0, Issuer::MAX_MINUTES + 1] {
        let (status, body) = post_exchange(
            app.clone(),
            &cookie,
            &json!({"audience": "orders-us", "minutes": minutes}).to_string(),
        )
        .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::BAD_REQUEST, Some("bad_lifetime"))
        );
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn an_unknown_audience_is_refused(pool: PgPool) {
    let (app, accounts) = central(pool);
    let new = ada(&accounts).await;
    let (status, body) = post_exchange(
        app,
        &bearer(new.token.as_str()),
        &json!({"audience": "billing"}).to_string(),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("unknown_audience"))
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn no_session_is_unauthorized(pool: PgPool) {
    let (app, accounts) = central(pool);
    let new = ada(&accounts).await;
    accounts.sign_out(new.token.as_str()).await.unwrap();
    let body = json!({"audience": "orders-eu"}).to_string();

    for headers in [vec![], bearer("not-a-session"), bearer(new.token.as_str())] {
        let (status, problem) = post_exchange(app.clone(), &headers, &body).await;
        assert_eq!(
            (status, problem["code"].as_str()),
            (StatusCode::UNAUTHORIZED, Some("unauthorized")),
            "{headers:?}"
        );
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn an_access_token_cannot_buy_another(pool: PgPool) {
    let (app, accounts) = central(pool);
    let new = ada(&accounts).await;
    let subject = Subject::from(new.account);
    let token = Issuer::new(key(), ISSUER, ["accounts"])
        .issue(&subject, "accounts", 5)
        .unwrap();
    let (status, problem) = post_exchange(
        app,
        &bearer(token.as_str()),
        &json!({"audience": "orders-eu"}).to_string(),
    )
    .await;
    assert_eq!(
        (status, problem["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("unauthorized"))
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_body_that_does_not_read_is_a_problem(pool: PgPool) {
    let (app, accounts) = central(pool);
    let new = ada(&accounts).await;
    let (status, problem) =
        post_exchange(app, &bearer(new.token.as_str()), "{\"audience\": 7}").await;
    assert!(status.is_client_error(), "{status}");
    assert!(problem["code"].is_string(), "{problem}");
}
