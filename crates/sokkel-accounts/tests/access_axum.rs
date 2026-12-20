//! Access tokens through the `SignedIn` extractor, with no storage: a
//! service that takes tokens only, one that takes sessions and tokens, and
//! one that takes sessions only.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::get;
use chrono::{TimeDelta, Utc};
use http_body_util::BodyExt;
use sokkel_accounts::access::{Claims, Issuer, SigningKey, Subject, Verifier, VerifyError};
use sokkel_accounts::axum::{Authenticator, SignedIn};
use sokkel_accounts::{AccountId, Email, Role, RoleSet};
use sokkel_problems::Problem;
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

fn verifier() -> Verifier {
    Verifier::new(ISSUER, "orders").with_key(key().public_key())
}

fn ada() -> Subject<Access> {
    Subject::new(
        AccountId::new(uuid::Uuid::nil()),
        Email::parse("ada@example.org").unwrap(),
    )
    .with_name("Ada")
    .with_roles(RoleSet::new([Access::Member]))
}

fn token_for(audience: &str) -> String {
    Issuer::new(key(), ISSUER, ["orders", "billing"])
        .issue(&ada(), audience, 5)
        .unwrap()
        .into_string()
}

/// A service with no sessions: who is signed in comes from the token.
#[derive(Clone)]
struct TokensOnly {
    verifier: Verifier,
}

impl Authenticator for TokensOnly {
    type Account = Claims<Access>;

    async fn authenticate(&self, _session: &str) -> Result<Option<Claims<Access>>, Problem> {
        Ok(None)
    }

    fn access_token(&self, token: &str) -> Option<Result<Claims<Access>, VerifyError>> {
        Some(self.verifier.verify(token))
    }
}

/// A service with one session, `good`, that takes tokens too.
#[derive(Clone)]
struct Both {
    verifier: Option<Verifier>,
}

impl Authenticator for Both {
    type Account = AccountId;

    async fn authenticate(&self, token: &str) -> Result<Option<AccountId>, Problem> {
        Ok((token == "good").then(|| AccountId::new(uuid::Uuid::max())))
    }

    fn cookie_name(&self) -> Option<&str> {
        Some("session")
    }

    fn access_token(&self, token: &str) -> Option<Result<AccountId, VerifyError>> {
        let verifier = self.verifier.as_ref()?;
        Some(
            verifier
                .verify::<Access>(token)
                .map(|claims| claims.account),
        )
    }
}

async fn me(signed_in: SignedIn<Claims<Access>>) -> String {
    let claims = &signed_in.account;
    format!("{} {}", claims.email, claims.name.as_deref().unwrap_or(""))
}

async fn admin(signed_in: SignedIn<Claims<Access>>) -> Result<&'static str, Problem> {
    signed_in.account.require(Access::Admin)?;
    Ok("admin")
}

async fn who(signed_in: SignedIn<AccountId>) -> String {
    let how = if signed_in.is_access_token() {
        "token"
    } else {
        "session"
    };
    format!("{} {how}", signed_in.account)
}

fn tokens_only() -> Router {
    Router::new()
        .route("/me", get(me))
        .route("/admin", get(admin))
        .with_state(TokensOnly {
            verifier: verifier(),
        })
}

fn both(verifier: Option<Verifier>) -> Router {
    Router::new()
        .route("/me", get(who))
        .with_state(Both { verifier })
}

async fn call(
    app: Router,
    path: &str,
    headers: &[(header::HeaderName, String)],
) -> (StatusCode, String) {
    let mut request = Request::get(path);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let response = app
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn bearer(token: &str) -> Vec<(header::HeaderName, String)> {
    vec![(header::AUTHORIZATION, format!("Bearer {token}"))]
}

fn code(body: &str) -> String {
    let problem: serde_json::Value = serde_json::from_str(body).unwrap();
    problem["code"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_token_signs_the_request_in_without_storage() {
    let (status, body) = call(tokens_only(), "/me", &bearer(&token_for("orders"))).await;
    assert_eq!(
        (status, body.as_str()),
        (StatusCode::OK, "ada@example.org Ada")
    );
}

#[tokio::test]
async fn the_tokens_roles_are_checked_as_a_sessions_are() {
    let (status, body) = call(tokens_only(), "/admin", &bearer(&token_for("orders"))).await;
    assert_eq!(
        (status, code(&body).as_str()),
        (StatusCode::FORBIDDEN, "forbidden")
    );
}

#[tokio::test]
async fn a_refused_token_is_unauthorized() {
    let tampered = {
        let token = token_for("orders");
        let (rest, signature) = token.rsplit_once('.').unwrap();
        let flipped = if signature.starts_with('A') { "B" } else { "A" };
        format!("{rest}.{flipped}{}", &signature[1..])
    };
    for headers in [
        vec![],
        bearer("a.b.c"),
        bearer(&token_for("billing")),
        bearer(&tampered),
        bearer("good"),
        vec![(header::COOKIE, format!("session={}", token_for("orders")))],
    ] {
        let (status, body) = call(tokens_only(), "/me", &headers).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{headers:?}");
        assert_eq!(code(&body), "unauthorized", "{headers:?}");
    }
}

#[tokio::test]
async fn an_expired_token_says_so() {
    let expired = Issuer::new(key(), ISSUER, ["orders"])
        .issue_at(&ada(), "orders", 5, Utc::now() - TimeDelta::hours(1))
        .unwrap();
    let (status, body) = call(tokens_only(), "/me", &bearer(expired.as_str())).await;
    assert_eq!(
        (status, code(&body).as_str()),
        (StatusCode::UNAUTHORIZED, "token_expired")
    );
}

#[tokio::test]
async fn a_service_may_take_sessions_and_tokens() {
    let app = || both(Some(verifier()));
    let (status, body) = call(app(), "/me", &bearer("good")).await;
    assert_eq!(
        (status, body.as_str()),
        (
            StatusCode::OK,
            format!("{} session", uuid::Uuid::max()).as_str()
        )
    );
    let (status, body) = call(app(), "/me", &[(header::COOKIE, "session=good".into())]).await;
    assert_eq!((status, body.ends_with(" session")), (StatusCode::OK, true));

    let (status, body) = call(app(), "/me", &bearer(&token_for("orders"))).await;
    assert_eq!(
        (status, body.as_str()),
        (
            StatusCode::OK,
            format!("{} token", uuid::Uuid::nil()).as_str()
        )
    );

    // A token for another service is not tried as a session.
    let (status, _) = call(app(), "/me", &bearer(&token_for("billing"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_service_with_sessions_only_takes_no_token() {
    let (status, body) = call(both(None), "/me", &bearer(&token_for("orders"))).await;
    assert_eq!(
        (status, code(&body).as_str()),
        (StatusCode::UNAUTHORIZED, "unauthorized")
    );
    let (status, _) = call(both(None), "/me", &bearer("good")).await;
    assert_eq!(status, StatusCode::OK);
}
