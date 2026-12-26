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

/// What the [`exchange`] handler needs from the server's state, in
/// addition to the session: the [`Issuer`], and who a signed-in account
/// is.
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

    /// Who the signed-in `account` is, as a token will say. It has the id,
    /// the email, and the roles that the token carries. It has the display
    /// name if the application keeps one. None for an account that no
    /// longer exists (`401`).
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
    /// How many minutes it must last: at most [`Issuer::MAX_MINUTES`]. If
    /// left out, [`Issuer::DEFAULT_MINUTES`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
}

/// The answer of [`exchange`], in the shape of an OAuth 2 token response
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

/// A handler that exchanges the session of the request for an access
/// token. The session is a bearer session token or the session cookie, as
/// [`SignedIn`] reads them. The JSON body names the audience:
/// `{"audience": "orders", "minutes": 5}`. `minutes` is optional.
///
/// The refusals are problems:
///
/// - `401 unauthorized`: there is no live session, the account no longer
///   exists, or an access token signed the request in. A token cannot buy
///   a newer one, because the newer one would outlive the sign-out.
/// - `400 unknown_audience`: the issuer does not issue for the audience.
/// - `400 bad_lifetime`: the lifetime is zero or over
///   [`Issuer::MAX_MINUTES`].
/// - `400` or `415`: the body cannot be read. `sokkel-problems` answers a
///   JSON rejection this way.
///
/// It is a `POST` like any other route on the session. If a cookie carries
/// the session, put it behind [`CrossSiteGuard`](super::CrossSiteGuard).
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
