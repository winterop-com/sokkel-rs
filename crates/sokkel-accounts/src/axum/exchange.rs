//! Exchanging a session for an access token, on the service that keeps the
//! accounts.

use std::fmt;
use std::future::Future;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use serde::{Deserialize, Serialize};
use sokkel_problems::Problem;

use super::{Authenticator, SignedIn};
use crate::Role;
use crate::access::{AccessToken, IssueError, Issuer, Subject};

/// What the [`exchange`] handler needs of the server's state, beyond
/// reading the session: the [`Issuer`], and who a signed-in account is.
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Access { Member }
/// # impl sokkel_accounts::Role for Access {
/// #     const ALL: &'static [Access] = &[Access::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// use std::sync::Arc;
///
/// use sokkel_accounts::access::{Issuer, Subject};
/// use sokkel_accounts::axum::{Authenticator, Exchange};
/// use sokkel_accounts::postgres::{Accounts, Caller};
/// use sokkel_problems::Problem;
///
/// #[derive(Clone)]
/// struct App {
///     accounts: Accounts<Access>,
///     issuer: Arc<Issuer>,
/// }
///
/// impl Authenticator for App {
///     type Account = Caller<Access>;
///
///     async fn authenticate(&self, token: &str) -> Result<Option<Caller<Access>>, Problem> {
///         Ok(self.accounts.authenticate(token).await?)
///     }
/// }
///
/// impl Exchange for App {
///     type Role = Access;
///
///     fn issuer(&self) -> &Issuer {
///         &self.issuer
///     }
///
///     async fn subject(&self, caller: &Caller<Access>) -> Result<Option<Subject<Access>>, Problem> {
///         let account = self.accounts.account(caller.account).await?;
///         // The display name, from the application's own tables, would be added here.
///         Ok(account.map(Subject::from))
///     }
/// }
/// ```
pub trait Exchange: Authenticator {
    /// The application's role type.
    type Role: Role;

    /// The issuer, with its key and the audiences it issues for.
    fn issuer(&self) -> &Issuer;

    /// Who the signed-in `account` is, as a token will say: its id and
    /// email, its display name if the application keeps one, and the roles
    /// the token carries. None for an account that is gone (`401`).
    fn subject(
        &self,
        account: &Self::Account,
    ) -> impl Future<Output = Result<Option<Subject<Self::Role>>, Problem>> + Send;
}

/// What a client sends to exchange its session for an access token.
///
/// ```
/// use sokkel_accounts::axum::ExchangeRequest;
///
/// let request: ExchangeRequest = serde_json::from_str(r#"{"audience": "orders"}"#)?;
/// assert_eq!((request.audience.as_str(), request.minutes), ("orders", None));
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeRequest {
    /// The service the token is for: one the issuer issues for.
    pub audience: String,
    /// How many minutes it should last: [`Issuer::DEFAULT_MINUTES`] when
    /// left out, at most [`Issuer::MAX_MINUTES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
}

/// The [`exchange`]'s answer, in the shape of an OAuth 2 token response
/// (RFC 6749, section 5.1). Its `Debug` hides the token.
///
/// ```
/// use sokkel_accounts::axum::ExchangeResponse;
///
/// let response: ExchangeResponse = serde_json::from_str(
///     r#"{"access_token": "a.b.c", "token_type": "Bearer", "expires_in": 300}"#,
/// )?;
/// assert_eq!(response.expires_in, 300);
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExchangeResponse {
    /// The token, to send as `Authorization: Bearer <token>` to the
    /// service it is for.
    pub access_token: String,
    /// Always `Bearer`.
    pub token_type: String,
    /// How many seconds it lasts from now.
    pub expires_in: u64,
}

impl ExchangeResponse {
    /// The answer for `token`, issued to last `minutes`.
    ///
    /// ```
    /// use sokkel_accounts::access::AccessToken;
    /// use sokkel_accounts::axum::ExchangeResponse;
    ///
    /// fn answer(token: AccessToken) -> ExchangeResponse {
    ///     ExchangeResponse::new(token, 5)
    /// }
    /// ```
    pub fn new(token: AccessToken, minutes: u32) -> ExchangeResponse {
        ExchangeResponse {
            access_token: token.into_string(),
            token_type: "Bearer".to_owned(),
            expires_in: u64::from(minutes) * 60,
        }
    }
}

impl fmt::Debug for ExchangeResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExchangeResponse")
            .field("access_token", &"hidden")
            .field("token_type", &self.token_type)
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

/// A handler exchanging the request's session (a bearer session token or
/// the session cookie, as [`SignedIn`] reads them) for an access token for
/// the audience the JSON body names: `{"audience": "orders", "minutes":
/// 5}`, `minutes` optional.
///
/// Refusals, as problems: no live session, a request signed in by an
/// access token (a token cannot buy a newer one, which would outlive
/// signing out), or an account that is gone: `401 unauthorized`. An
/// audience the issuer does not issue for: `400 unknown_audience`. A
/// lifetime of zero or over [`Issuer::MAX_MINUTES`]: `400 bad_lifetime`.
/// A body that does not read: `400` or `415`, as `sokkel-problems` answers
/// a JSON rejection.
///
/// It is a `POST` like any other route on the session: behind
/// [`CrossSiteGuard`](super::CrossSiteGuard) when the session rides on a
/// cookie.
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Access { Member }
/// # impl sokkel_accounts::Role for Access {
/// #     const ALL: &'static [Access] = &[Access::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// # use std::sync::Arc;
/// # use sokkel_accounts::access::{Issuer, Subject};
/// # use sokkel_accounts::axum::{Authenticator, Exchange};
/// # use sokkel_accounts::postgres::{Accounts, Caller};
/// # use sokkel_problems::Problem;
/// # #[derive(Clone)]
/// # struct App { accounts: Accounts<Access>, issuer: Arc<Issuer> }
/// # impl Authenticator for App {
/// #     type Account = Caller<Access>;
/// #     async fn authenticate(&self, token: &str) -> Result<Option<Caller<Access>>, Problem> {
/// #         Ok(self.accounts.authenticate(token).await?)
/// #     }
/// # }
/// # impl Exchange for App {
/// #     type Role = Access;
/// #     fn issuer(&self) -> &Issuer { &self.issuer }
/// #     async fn subject(&self, caller: &Caller<Access>) -> Result<Option<Subject<Access>>, Problem> {
/// #         Ok(self.accounts.account(caller.account).await?.map(Subject::from))
/// #     }
/// # }
/// use axum::{Router, routing::post};
/// use sokkel_accounts::axum::exchange;
///
/// fn router(app: App) -> Router {
///     Router::new()
///         .route("/access-token", post(exchange::<App>))
///         .with_state(app)
/// }
/// ```
pub async fn exchange<S>(
    State(state): State<S>,
    signed_in: SignedIn<S::Account>,
    request: Result<Json<ExchangeRequest>, JsonRejection>,
) -> Result<Json<ExchangeResponse>, Problem>
where
    S: Exchange + Clone + Send + Sync + 'static,
{
    if signed_in.is_access_token() {
        return Err(Problem::unauthorized());
    }
    let Json(request) = request?;
    let issuer = state.issuer();
    if !issuer.issues_for(&request.audience) {
        return Err(IssueError::UnknownAudience(request.audience).into());
    }
    let minutes = request.minutes.unwrap_or(Issuer::DEFAULT_MINUTES);
    let subject = state
        .subject(&signed_in.account)
        .await?
        .ok_or_else(Problem::unauthorized)?;
    let token = issuer.issue(&subject, &request.audience, minutes)?;
    Ok(Json(ExchangeResponse::new(token, minutes)))
}
