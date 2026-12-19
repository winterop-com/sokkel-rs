//! The signed-in account as an axum extractor (the `axum` feature), the
//! session cookie, and the guard against requests another site causes.
//!
//! A handler that takes [`SignedIn`] runs only for a request with a live
//! session: its token read from `Authorization: Bearer <token>`, or from a
//! cookie, and looked up by the server state's [`Authenticator`]. Any
//! other request is answered `401 unauthorized` as a
//! [`Problem`]. [`SessionCookie`] says which cookie a request's session is
//! in and makes the headers that set and end it; [`CrossSiteGuard`] is the
//! layer a server whose session rides on a cookie puts in front. See the
//! [crate guide](crate#axum) and
//! [cookies and cross-site requests](crate#cookies-and-cross-site-requests).

mod cookie;
mod guard;

pub use cookie::{SameSite, Secure, SessionCookie, SetCookie};
pub use guard::{CrossSiteGuard, CrossSiteService, from_another_site, host_allowed, same_origin};

use std::future::Future;

use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::request::Parts;
use sokkel_problems::Problem;

use crate::SessionToken;

/// What turns a session token into the account behind it: implemented by
/// the server's state, so [`SignedIn`] can extract it.
///
/// With the `postgres` feature,
/// [`postgres::Accounts`](crate::postgres::Accounts) implements it, so a
/// router whose state is the accounts needs nothing more. A state with more
/// in it implements it by handing the token on:
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Role { Member }
/// # impl sokkel_accounts::Role for Role {
/// #     const ALL: &'static [Role] = &[Role::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// use sokkel_accounts::axum::Authenticator;
/// use sokkel_accounts::postgres::{Accounts, Caller};
/// use sokkel_problems::Problem;
///
/// #[derive(Clone)]
/// struct App {
///     accounts: Accounts<Role>,
///     // the rest of the server's state
/// }
///
/// impl Authenticator for App {
///     type Account = Caller<Role>;
///
///     async fn authenticate(&self, token: &str) -> Result<Option<Caller<Role>>, Problem> {
///         self.accounts.authenticate(token).await.map_err(Problem::from)
///     }
///
///     fn cookie_name(&self) -> Option<&str> {
///         Some("session")
///     }
/// }
/// ```
pub trait Authenticator: Send + Sync {
    /// What a handler gets for a live session: who is asking.
    type Account: Send;

    /// The account holding `token`, or none for a token that is unknown
    /// or has ended. An error is the server's failure, answered as is.
    fn authenticate(
        &self,
        token: &str,
    ) -> impl Future<Output = Result<Option<Self::Account>, Problem>> + Send;

    /// The session cookie a browser's token is read from when a request
    /// has no bearer token, if any. None by default.
    ///
    /// Its [`SessionCookie::token`] picks the cookie for each request: by
    /// default only a request that names its client in a header carries
    /// one, and the client's name picks which. A cookie is sent by the
    /// browser whatever page caused the request, so a server with one puts
    /// [`CrossSiteGuard`] in front of its routes.
    ///
    /// ```
    /// use sokkel_accounts::axum::{Authenticator, SameSite, SessionCookie};
    /// use sokkel_problems::Problem;
    ///
    /// struct App {
    ///     cookie: SessionCookie,
    /// }
    ///
    /// impl Authenticator for App {
    ///     type Account = String;
    ///
    ///     async fn authenticate(&self, token: &str) -> Result<Option<String>, Problem> {
    ///         Ok((token == "good").then(|| "ada".to_owned()))
    ///     }
    ///
    ///     fn session_cookie(&self) -> Option<&SessionCookie> {
    ///         Some(&self.cookie)
    ///     }
    /// }
    ///
    /// let app = App { cookie: SessionCookie::new("session").path("/api").same_site(SameSite::Strict) };
    /// # drop(app);
    /// ```
    fn session_cookie(&self) -> Option<&SessionCookie> {
        None
    }

    /// The name of one cookie a browser's token is read from, on any
    /// request without a bearer token (and without a
    /// [`session_cookie`](Authenticator::session_cookie) token), if any.
    /// None by default.
    ///
    /// [`session_cookie`](Authenticator::session_cookie) is the fuller
    /// form, with the headers that set and end the cookie. A cookie is sent
    /// by the browser whatever page caused the request, so with one, put
    /// [`CrossSiteGuard`] in front of the routes, and keep requests that
    /// change things off `GET`.
    fn cookie_name(&self) -> Option<&str> {
        None
    }
}

/// The signed-in account behind a request, and its session's token (to
/// sign this session out).
///
/// Extracting it reads the token from `Authorization: Bearer <token>`,
/// or, without one, from the state's
/// [session cookie](Authenticator::session_cookie) or
/// [cookie](Authenticator::cookie_name), and asks the state's
/// [`Authenticator`]. No token, or a token that is
/// unknown or has ended, is refused with
/// [`Problem::unauthorized`](sokkel_problems::Problem::unauthorized)
/// (401, `unauthorized`).
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Role { Member, Editor }
/// # impl sokkel_accounts::Role for Role {
/// #     const ALL: &'static [Role] = &[Role::Member, Role::Editor];
/// #     fn name(self) -> &'static str { match self { Role::Member => "member", Role::Editor => "editor" } }
/// # }
/// use axum::{Router, routing::get};
/// use sokkel_accounts::axum::SignedIn;
/// use sokkel_accounts::postgres::{Accounts, Caller};
/// use sokkel_problems::Problem;
///
/// async fn me(signed_in: SignedIn<Caller<Role>>) -> String {
///     format!("account {}", signed_in.account.account)
/// }
///
/// async fn edit(signed_in: SignedIn<Caller<Role>>) -> Result<&'static str, Problem> {
///     signed_in.account.require(Role::Editor)?; // 403 otherwise
///     Ok("edited")
/// }
///
/// fn router(accounts: Accounts<Role>) -> Router {
///     Router::new()
///         .route("/me", get(me))
///         .route("/edit", get(edit))
///         .with_state(accounts)
/// }
/// ```
#[derive(Debug)]
pub struct SignedIn<A> {
    /// Who is asking, as the [`Authenticator`] gave it.
    pub account: A,
    token: SessionToken,
}

impl<A> SignedIn<A> {
    /// The session's token, as the request sent it: to sign this session
    /// out.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Role { Member }
    /// # impl sokkel_accounts::Role for Role {
    /// #     const ALL: &'static [Role] = &[Role::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use axum::extract::State;
    /// use axum::http::StatusCode;
    /// use sokkel_accounts::axum::SignedIn;
    /// use sokkel_accounts::postgres::{Accounts, Caller};
    /// use sokkel_problems::Problem;
    ///
    /// async fn sign_out(
    ///     State(accounts): State<Accounts<Role>>,
    ///     signed_in: SignedIn<Caller<Role>>,
    /// ) -> Result<StatusCode, Problem> {
    ///     accounts.sign_out(signed_in.token().as_str()).await?;
    ///     Ok(StatusCode::NO_CONTENT)
    /// }
    /// ```
    pub fn token(&self) -> &SessionToken {
        &self.token
    }

    /// The account and the token, apart.
    ///
    /// ```
    /// use sokkel_accounts::axum::SignedIn;
    ///
    /// fn parts(signed_in: SignedIn<u64>) -> (u64, String) {
    ///     let (account, token) = signed_in.into_parts();
    ///     (account, token.into_string())
    /// }
    /// ```
    pub fn into_parts(self) -> (A, SessionToken) {
        (self.account, self.token)
    }
}

impl<S> FromRequestParts<S> for SignedIn<S::Account>
where
    S: Authenticator,
{
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Problem> {
        let headers = &parts.headers;
        let token = bearer_token(headers)
            .or_else(|| state.session_cookie().and_then(|c| c.token(headers)))
            .or_else(|| {
                state
                    .cookie_name()
                    .and_then(|name| cookie_token(headers, name))
            })
            .ok_or_else(Problem::unauthorized)?
            .to_owned();
        let account = state
            .authenticate(&token)
            .await?
            .ok_or_else(Problem::unauthorized)?;
        Ok(SignedIn {
            account,
            token: SessionToken::from(token),
        })
    }
}

/// The token in a request's `Authorization: Bearer <token>` header,
/// trimmed; none without one.
///
/// ```
/// use axum::http::{HeaderMap, HeaderValue, header::AUTHORIZATION};
/// use sokkel_accounts::axum::bearer_token;
///
/// let mut headers = HeaderMap::new();
/// assert_eq!(bearer_token(&headers), None);
/// headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer abc123"));
/// assert_eq!(bearer_token(&headers), Some("abc123"));
/// ```
pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

/// The value of the cookie `name` in a request's `Cookie` headers; none
/// without one.
///
/// ```
/// use axum::http::{HeaderMap, HeaderValue, header::COOKIE};
/// use sokkel_accounts::axum::cookie_token;
///
/// let mut headers = HeaderMap::new();
/// headers.insert(COOKIE, HeaderValue::from_static("theme=dark; session=abc123"));
/// assert_eq!(cookie_token(&headers, "session"), Some("abc123"));
/// assert_eq!(cookie_token(&headers, "other"), None);
/// ```
pub fn cookie_token<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| value.trim_matches('"'))
        .filter(|value| !value.is_empty())
}

#[cfg(feature = "postgres")]
mod postgres {
    use sokkel_problems::Problem;

    use crate::Role;
    use crate::postgres::{Accounts, Caller, Error};

    impl<R: Role> super::Authenticator for Accounts<R> {
        type Account = Caller<R>;

        async fn authenticate(&self, token: &str) -> Result<Option<Caller<R>>, Problem> {
            Accounts::authenticate(self, token)
                .await
                .map_err(Problem::from)
        }
    }

    impl<R: Role> Caller<R> {
        /// [`Problem::forbidden`] (403, `forbidden`) unless the caller's
        /// roles allow what `role` may do.
        ///
        /// ```
        /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        /// # enum R { Member, Editor }
        /// # impl sokkel_accounts::Role for R {
        /// #     const ALL: &'static [R] = &[R::Member, R::Editor];
        /// #     fn name(self) -> &'static str { match self { R::Member => "member", R::Editor => "editor" } }
        /// # }
        /// use sokkel_accounts::RoleSet;
        /// use sokkel_accounts::postgres::{AccountId, Caller};
        ///
        /// let caller = Caller { account: AccountId::new(uuid::Uuid::nil()), roles: RoleSet::new([R::Member]) };
        /// assert!(caller.require(R::Member).is_ok());
        /// assert_eq!(caller.require(R::Editor).unwrap_err().status().as_u16(), 403);
        /// ```
        pub fn require(&self, role: R) -> Result<(), Problem> {
            if self.may(role) {
                Ok(())
            } else {
                Err(Problem::forbidden())
            }
        }
    }

    /// The refusals as problems with stable codes; failures as `500
    /// internal`, their cause logged and not sent. A lockout's problem
    /// says in its message how long to wait; a server that wants a
    /// `Retry-After` header reads it from the error before converting.
    ///
    /// ```
    /// use sokkel_accounts::postgres::Error;
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::from(Error::EmailTaken);
    /// assert_eq!((problem.status().as_u16(), problem.code()), (409, "email_taken"));
    /// ```
    impl From<Error> for Problem {
        fn from(error: Error) -> Problem {
            let detail = error.to_string();
            match error {
                Error::BadEmail => Problem::bad_request("bad_email", detail),
                Error::WeakPassword(_) => Problem::bad_request("weak_password", detail),
                Error::EmailTaken => Problem::conflict("email_taken", detail),
                Error::BadCredentials => Problem::new(
                    axum::http::StatusCode::UNAUTHORIZED,
                    "bad_credentials",
                    detail,
                ),
                Error::LockedOut { retry_after } => {
                    Problem::too_many_requests("locked_out", wait(&detail, retry_after))
                }
                Error::BadSetupCode => {
                    Problem::new(axum::http::StatusCode::FORBIDDEN, "bad_setup_code", detail)
                }
                Error::TooManyTries { retry_after } => {
                    Problem::too_many_requests("too_many_tries", wait(&detail, retry_after))
                }
                Error::Claimed => Problem::conflict("claimed", detail),
                Error::NoSuchAccount => Problem::not_found(detail),
                error @ (Error::Corrupt(_) | Error::Hashing(_) | Error::Database(_)) => {
                    Problem::internal().with_cause(error)
                }
            }
        }
    }

    /// `detail` with how long to wait, in whole minutes, rounded up.
    fn wait(detail: &str, retry_after: std::time::Duration) -> String {
        let minutes = retry_after.as_secs().div_ceil(60).max(1);
        let unit = if minutes == 1 { "minute" } else { "minutes" };
        format!(
            "{} Wait {minutes} {unit}.",
            detail.trim_end_matches(" Try again later.")
        )
    }
}
