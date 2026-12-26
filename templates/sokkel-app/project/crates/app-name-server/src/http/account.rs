//! Signing up, in and out, and who is signed in, on `sokkel-accounts`.
//!
//! A web app names itself in `X-Client`, such as `app`, and gets its
//! session in that app's `HttpOnly` cookie rather than in the answer, so
//! no script on the page can read it; signing out ends the cookie. Any other caller (a
//! script, a test, a phone app keeping its own token) gets the token in
//! the answer and sends it as `Authorization: Bearer`, which comes first
//! when both are sent.

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use sokkel_accounts::RoleSet;
use sokkel_accounts::axum::{SetCookie, SignedIn};
use sokkel_accounts::postgres::{Account, Caller, NewSession};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::error::{ApiResult, Problem};
use super::extract::Json;
use crate::access::Access;
use crate::state::AppState;

/// The most bytes the body of a request to these routes can have. An
/// email, a password and a label need far less.
const BODY_MAX: usize = 16 * 1024;

/// The account routes.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(sign_up))
        .routes(routes!(sign_in))
        .routes(routes!(sign_out))
        .routes(routes!(me))
        .layer(DefaultBodyLimit::max(BODY_MAX))
}

/// An email and a password, to sign up or in with.
#[derive(Deserialize, ToSchema)]
pub struct Credentials {
    /// The account's email address.
    pub email: String,
    /// The password: at least 10 characters for a new account.
    pub password: String,
    /// What the device calls itself, to tell sessions apart.
    #[serde(default)]
    pub label: String,
}

/// The signed-in account.
#[derive(Serialize, ToSchema)]
pub struct Me {
    /// The account's id.
    pub id: Uuid,
    /// The email address, as it was typed.
    pub email: String,
    /// What the account may do: `member`, `admin`.
    pub roles: Vec<String>,
}

impl From<&Account<Access>> for Me {
    fn from(account: &Account<Access>) -> Me {
        Me {
            id: account.id().uuid(),
            email: account.email().as_str().to_owned(),
            roles: account
                .roles()
                .names()
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }
}

/// A session just opened.
#[derive(Serialize, ToSchema)]
pub struct Signed {
    /// The session's bearer token, sent this once: keep it. Left out for a
    /// web app that named itself in `X-Client`, whose session is in its
    /// cookie.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// The account signed in.
    pub me: Me,
}

/// A new session handed over: in the web app's cookie, or in the answer.
fn hand_over(state: &AppState, headers: &HeaderMap, new: NewSession<Access>) -> (SetCookie, Json<Signed>) {
    let me = Me::from(&new.account);
    let (cookie, token) = state.cookie.hand_over(headers, new.token);
    let token = token.map(|t| t.into_string());
    (cookie, Json(Signed { token, me }))
}

/// Make an account
///
/// Makes an account with this email and password, as a member, and signs
/// it in on this device: in the web app's cookie when `X-Client` names it,
/// otherwise with the token in the answer.
///
/// **Who:** anyone.
#[utoipa::path(post, path = "/auth/sign-up", tag = "account", request_body = Credentials,
    params(("X-Client" = Option<String>, Header, description = "The web app signing up, such as `app`: its session goes in its cookie")),
    responses(
        (status = CREATED, body = Signed, description = "The account, signed in", headers(("set-cookie" = String, description = "The web app's session, `HttpOnly`, when `X-Client` names it"))),
        (status = BAD_REQUEST, body = Problem, description = "Not an email address (`bad_email`), or a password under 10 characters (`weak_password`)"),
        (status = CONFLICT, body = Problem, description = "The email has an account already (`email_taken`)"),
    ))]
async fn sign_up(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Credentials>,
) -> ApiResult<(StatusCode, SetCookie, Json<Signed>)> {
    let new = state
        .accounts
        .sign_up(
            &body.email,
            &body.password,
            RoleSet::new([Access::Member]),
            &body.label,
        )
        .await?;
    let (cookie, signed) = hand_over(&state, &headers, new);
    Ok((StatusCode::CREATED, cookie, signed))
}

/// Sign in
///
/// Opens a session for the account with this email and password: in the
/// web app's cookie when `X-Client` names it, otherwise with the token in
/// the answer. Five wrong passwords within 15 minutes lock the email for a
/// while.
///
/// **Who:** anyone.
#[utoipa::path(post, path = "/auth/sign-in", tag = "account", request_body = Credentials,
    params(("X-Client" = Option<String>, Header, description = "The web app signing in, such as `app`: its session goes in its cookie")),
    responses(
        (status = OK, body = Signed, description = "Signed in", headers(("set-cookie" = String, description = "The web app's session, `HttpOnly`, when `X-Client` names it"))),
        (status = UNAUTHORIZED, body = Problem, description = "The email or the password is wrong (`bad_credentials`)"),
        (status = TOO_MANY_REQUESTS, body = Problem, description = "Too many wrong passwords lately (`locked_out`); `Retry-After` says how long"),
    ))]
async fn sign_in(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Credentials>,
) -> ApiResult<(SetCookie, Json<Signed>)> {
    let new = state
        .accounts
        .sign_in(&body.email, &body.password, &body.label)
        .await?;
    Ok(hand_over(&state, &headers, new))
}

/// Sign out
///
/// Ends this session: its token no longer works, and a web app's cookie is
/// cleared.
///
/// **Who:** a signed-in account.
#[utoipa::path(post, path = "/auth/sign-out", tag = "account", security(("bearer" = [])),
    responses((status = NO_CONTENT, description = "Signed out")))]
async fn sign_out(
    State(state): State<AppState>,
    headers: HeaderMap,
    signed_in: SignedIn<Caller<Access>>,
) -> ApiResult<(SetCookie, StatusCode)> {
    state.accounts.sign_out(signed_in.token().as_str()).await?;
    Ok((state.cookie.clear(&headers), StatusCode::NO_CONTENT))
}

/// Who is signed in
///
/// The signed-in account: its email and roles.
///
/// **Who:** a signed-in account.
#[utoipa::path(get, path = "/me", tag = "account", security(("bearer" = [])),
    responses((status = OK, body = Me, description = "The signed-in account")))]
async fn me(
    State(state): State<AppState>,
    signed_in: SignedIn<Caller<Access>>,
) -> ApiResult<Json<Me>> {
    let account = state
        .accounts
        .account(signed_in.account.account)
        .await?
        .ok_or_else(Problem::unauthorized)?;
    Ok(Json(Me::from(&account)))
}
