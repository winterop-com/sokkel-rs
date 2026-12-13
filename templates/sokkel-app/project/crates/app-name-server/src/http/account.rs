//! Signing up, in and out, and who is signed in, on `sokkel-accounts`.

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use sokkel_accounts::RoleSet;
use sokkel_accounts::axum::SignedIn;
use sokkel_accounts::postgres::{Account, Caller, NewSession};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::error::{ApiResult, Problem};
use super::extract::Json;
use crate::access::Access;
use crate::state::AppState;

/// The account routes.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(sign_up))
        .routes(routes!(sign_in))
        .routes(routes!(sign_out))
        .routes(routes!(me))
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
    /// The session's bearer token, sent this once: keep it.
    pub token: String,
    /// The account signed in.
    pub me: Me,
}

impl From<NewSession<Access>> for Signed {
    fn from(new: NewSession<Access>) -> Signed {
        Signed {
            me: Me::from(&new.account),
            token: new.token.as_str().to_owned(),
        }
    }
}

/// Make an account
///
/// Makes an account with this email and password, as a member, and signs
/// it in on this device.
///
/// **Who:** anyone.
#[utoipa::path(post, path = "/auth/sign-up", tag = "account", request_body = Credentials,
    responses(
        (status = CREATED, body = Signed, description = "The account, signed in"),
        (status = BAD_REQUEST, body = Problem, description = "Not an email address (`bad_email`), or a password under 10 characters (`weak_password`)"),
        (status = CONFLICT, body = Problem, description = "The email has an account already (`email_taken`)"),
    ))]
async fn sign_up(
    State(state): State<AppState>,
    Json(body): Json<Credentials>,
) -> ApiResult<(StatusCode, Json<Signed>)> {
    let new = state
        .accounts
        .sign_up(
            &body.email,
            &body.password,
            RoleSet::new([Access::Member]),
            &body.label,
        )
        .await?;
    Ok((StatusCode::CREATED, Json(new.into())))
}

/// Sign in
///
/// Opens a session for the account with this email and password. Five
/// wrong passwords within 15 minutes lock the email for a while.
///
/// **Who:** anyone.
#[utoipa::path(post, path = "/auth/sign-in", tag = "account", request_body = Credentials,
    responses(
        (status = OK, body = Signed, description = "Signed in"),
        (status = UNAUTHORIZED, body = Problem, description = "The email or the password is wrong (`bad_credentials`)"),
        (status = TOO_MANY_REQUESTS, body = Problem, description = "Too many wrong passwords lately (`locked_out`); `Retry-After` says how long"),
    ))]
async fn sign_in(
    State(state): State<AppState>,
    Json(body): Json<Credentials>,
) -> ApiResult<Json<Signed>> {
    let new = state
        .accounts
        .sign_in(&body.email, &body.password, &body.label)
        .await?;
    Ok(Json(new.into()))
}

/// Sign out
///
/// Ends this session: its token no longer works.
///
/// **Who:** a signed-in account.
#[utoipa::path(post, path = "/auth/sign-out", tag = "account", security(("bearer" = [])),
    responses((status = NO_CONTENT, description = "Signed out")))]
async fn sign_out(
    State(state): State<AppState>,
    signed_in: SignedIn<Caller<Access>>,
) -> ApiResult<StatusCode> {
    state.accounts.sign_out(signed_in.token().as_str()).await?;
    Ok(StatusCode::NO_CONTENT)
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
