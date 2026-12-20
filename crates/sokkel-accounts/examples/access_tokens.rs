//! A central service and a regional one, in one process: the central one
//! exchanges a session for an access token, the regional one takes the
//! token with the public key alone, and the key is rotated without
//! refusing a token. No database: the central service's one session is
//! kept in memory, where a real one would use `postgres::Accounts`.
//!
//! ```sh
//! cargo run -p sokkel-accounts --example access_tokens --features access-tokens
//! ```
//!
//! It prints each request and its answer.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sokkel_accounts::access::{Claims, Issuer, SigningKey, Subject, Verifier, VerifyError};
use sokkel_accounts::axum::{Authenticator, Exchange, SignedIn, exchange};
use sokkel_accounts::{AccountId, Email, Role, RoleSet};
use sokkel_problems::Problem;
use tower::ServiceExt;

/// What an account may do.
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
const SESSION: &str = "ada-session";

/// The central service: who holds the one session, and the issuer.
#[derive(Clone)]
struct Central {
    ada: Subject<Access>,
    issuer: Arc<Issuer>,
}

impl Authenticator for Central {
    type Account = AccountId;

    async fn authenticate(&self, token: &str) -> Result<Option<AccountId>, Problem> {
        Ok((token == SESSION).then_some(self.ada.account))
    }
}

impl Exchange for Central {
    type Role = Access;

    fn issuer(&self) -> &Issuer {
        &self.issuer
    }

    async fn subject(&self, account: &AccountId) -> Result<Option<Subject<Access>>, Problem> {
        Ok((*account == self.ada.account).then(|| self.ada.clone()))
    }
}

/// A regional service: its own data, no sessions, the public keys.
#[derive(Clone)]
struct Regional {
    verifier: Arc<Verifier>,
}

impl Authenticator for Regional {
    type Account = Claims<Access>;

    async fn authenticate(&self, _session: &str) -> Result<Option<Claims<Access>>, Problem> {
        Ok(None) // no sessions here
    }

    fn access_token(&self, token: &str) -> Option<Result<Claims<Access>, VerifyError>> {
        Some(self.verifier.verify(token))
    }
}

async fn orders(signed_in: SignedIn<Claims<Access>>) -> Json<Value> {
    let claims = signed_in.account;
    Json(json!({
        "orders_of": claims.email.as_str(),
        "name": claims.name,
        "key": claims.key_id.as_str(),
    }))
}

async fn send(app: &Router, request: Request<Body>) -> Value {
    let line = format!("{} {}", request.method(), request.uri());
    let response = app
        .clone()
        .oneshot(request)
        .await
        .unwrap_or_else(|e| match e {});
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .map(|b| b.to_bytes())
        .unwrap_or_default();
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    println!("{line}\n  -> {status} {body}\n");
    body
}

fn exchange_request(audience: &str) -> Request<Body> {
    Request::post("/access-token")
        .header(header::AUTHORIZATION, format!("Bearer {SESSION}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "audience": audience }).to_string()))
        .unwrap_or_default()
}

fn orders_request(token: &Value) -> Request<Body> {
    let token = token["access_token"].as_str().unwrap_or_default();
    Request::get("/orders")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap_or_default()
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The keys would come from the environment: SIGNING_KEY_VAR on the
    // central service, PUBLIC_KEYS_VAR on the regional ones.
    let old = SigningKey::generate();
    let ada = Subject::new(
        AccountId::new(uuid::Uuid::now_v7()),
        Email::parse("ada@example.org")?,
    )
    .with_name("Ada Lovelace")
    .with_roles(RoleSet::new([Access::Member]));
    // The central service, as started with a signing key.
    let central = |key: &SigningKey| {
        Router::new()
            .route("/access-token", post(exchange::<Central>))
            .with_state(Central {
                ada: ada.clone(),
                issuer: Arc::new(Issuer::new(key.clone(), ISSUER, ["orders-eu"])),
            })
    };
    let regional = |keys: Vec<_>| {
        Router::new()
            .route("/orders", get(orders))
            .with_state(Regional {
                verifier: Arc::new(Verifier::new(ISSUER, "orders-eu").with_keys(keys)),
            })
    };

    println!("# A session buys a token, which the regional service takes.\n");
    let token = send(&central(&old), exchange_request("orders-eu")).await;
    let eu = regional(vec![old.public_key()]);
    send(&eu, orders_request(&token)).await;

    println!("# An audience the issuer does not know is refused.\n");
    send(&central(&old), exchange_request("billing")).await;

    println!("# Rotation: the regional service learns the new key, then the issuer switches.\n");
    let new = SigningKey::generate();
    let eu = regional(vec![old.public_key(), new.public_key()]);
    let newer = send(&central(&new), exchange_request("orders-eu")).await;
    send(&eu, orders_request(&token)).await;
    send(&eu, orders_request(&newer)).await;

    println!("# Once the old key's tokens have expired, it is removed.\n");
    let eu = regional(vec![new.public_key()]);
    send(&eu, orders_request(&token)).await;
    send(&eu, orders_request(&newer)).await;
    Ok(())
}
