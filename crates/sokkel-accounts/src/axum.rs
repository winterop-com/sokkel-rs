//! The signed-in account as an axum extractor (the `axum` feature), the
//! session cookie, and the guard against requests that another site
//! causes.
//!
//! A handler that takes [`SignedIn`] runs only for a request with a live
//! session. The token comes from `Authorization: Bearer <token>` or from a
//! cookie, and the server state's [`Authenticator`] looks it up. With the
//! `access-tokens` feature, the bearer token can also be a signed access
//! token. The state's verifier checks it without storage. Any other
//! request is answered `401 unauthorized` as a [`Problem`].
//!
//! - [`SessionCookie`] says which cookie has the session of a request, and
//!   makes the headers that set and end it.
//! - [`CrossSiteGuard`] is a layer. A server that keeps its session in a
//!   cookie must put it in front.
//!
//! See the [crate guide](crate#axum) and [cookies and cross-site
//! requests](crate#cookies-and-cross-site-requests).

mod cookie;
#[cfg(feature = "access-tokens")]
mod exchange;
mod guard;

pub use cookie::{SameSite, Secure, SessionCookie, SetCookie};
#[cfg(feature = "access-tokens")]
pub use exchange::{Exchange, ExchangeRequest, ExchangeResponse, exchange};
pub use guard::{
    BadOrigin, CrossSiteGuard, CrossSiteService, from_another_site, host_allowed, same_origin,
};

use std::future::Future;

use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::request::Parts;
use sokkel_problems::Problem;

use crate::SessionToken;

/// What turns a session token into its account. The server's state
/// implements it, so that [`SignedIn`] can extract the account.
///
/// A state takes sessions, access tokens (the `access-tokens` feature), or
/// both:
///
/// - [`authenticate`](Authenticator::authenticate) looks up a session. A
///   service that keeps no sessions answers `Ok(None)`.
/// - `access_token` checks a signed access token without storage. By
///   default it takes none.
///
/// See the [crate guide](crate#access-tokens).
///
/// With the `postgres` feature,
/// [`postgres::Accounts`](crate::postgres::Accounts) implements it. Thus a
/// router whose state is the accounts needs nothing more. A state with
/// more in it implements it, and passes the token on:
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

    /// The account that has the session `token`. It is none for a token
    /// that is unknown or has ended, and always none for a state that
    /// keeps no sessions. An error is the server's failure, and is
    /// answered as it is.
    fn authenticate(
        &self,
        token: &str,
    ) -> impl Future<Output = Result<Option<Self::Account>, Problem>> + Send;

    /// The session cookie, if any, from which a browser's token is read
    /// when a request has no bearer token. None by default.
    ///
    /// Its [`SessionCookie::token`] picks the cookie for each request. By
    /// default, only a request that names its client in a header carries
    /// one, and the name of the client picks which. The browser sends a
    /// cookie whatever page caused the request. Thus a server with a
    /// cookie must put [`CrossSiteGuard`] in front of its routes.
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

    /// The name of one cookie, if any, from which a browser's token is
    /// read. None by default. It applies to any request without a bearer
    /// token and without a
    /// [`session_cookie`](Authenticator::session_cookie) token.
    ///
    /// [`session_cookie`](Authenticator::session_cookie) is the fuller
    /// form, with the headers that set and end the cookie. The browser
    /// sends a cookie whatever page caused the request. Thus, if you use
    /// one, put [`CrossSiteGuard`] in front of the routes. Do not use
    /// `GET` for requests that change things.
    fn cookie_name(&self) -> Option<&str> {
        None
    }

    /// The account that a signed access token is about (the
    /// `access-tokens` feature). It is none when the state takes no access
    /// tokens, which is the default.
    ///
    /// [`SignedIn`] asks it for a bearer token shaped as a JWS (three
    /// parts, two dots). A session token never has that shape. For any
    /// other token, it asks [`authenticate`](Authenticator::authenticate).
    ///
    /// No storage is involved: a [`Verifier`](crate::access::Verifier)
    /// checks the token with the issuer's public keys. A refused token is
    /// `401`. An expired token is `token_expired`, so the client gets a
    /// new one. Access tokens are read from the `Authorization` header
    /// only, never from a cookie.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::access::{Claims, Verifier, VerifyError};
    /// use sokkel_accounts::axum::Authenticator;
    /// use sokkel_problems::Problem;
    ///
    /// /// A service with a database of its own, and no sessions: who is
    /// /// signed in comes from the access token alone.
    /// #[derive(Clone)]
    /// struct Orders {
    ///     verifier: Verifier,
    /// }
    ///
    /// impl Authenticator for Orders {
    ///     type Account = Claims<Access>;
    ///
    ///     async fn authenticate(&self, _session: &str) -> Result<Option<Claims<Access>>, Problem> {
    ///         Ok(None) // no sessions here
    ///     }
    ///
    ///     fn access_token(&self, token: &str) -> Option<Result<Claims<Access>, VerifyError>> {
    ///         Some(self.verifier.verify(token))
    ///     }
    /// }
    /// ```
    #[cfg(feature = "access-tokens")]
    fn access_token(
        &self,
        token: &str,
    ) -> Option<Result<Self::Account, crate::access::VerifyError>> {
        let _ = token;
        None
    }
}

/// The signed-in account of a request, and the token of its session (to
/// sign this session out).
///
/// The extractor reads the token from `Authorization: Bearer <token>`. If
/// there is none, it reads the state's [session
/// cookie](Authenticator::session_cookie) or
/// [cookie](Authenticator::cookie_name). It then asks the state's
/// [`Authenticator`].
///
/// If there is no token, or the token is unknown or has ended, the request
/// is refused with
/// [`Problem::unauthorized`](sokkel_problems::Problem::unauthorized) (401,
/// `unauthorized`).
///
/// If the state takes access tokens (the `access-tokens` feature), a
/// bearer access token goes to `Authenticator::access_token` instead. The
/// handler gets the account the same way.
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
    /// The caller, as the [`Authenticator`] gave it.
    pub account: A,
    token: SessionToken,
    access: bool,
}

impl<A> SignedIn<A> {
    /// The token of the session, as the request sent it: to sign this
    /// session out. For a request signed in by an access token, it is the
    /// text of that token, which names no session (see
    /// [`is_access_token`](SignedIn::is_access_token)).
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

    /// The account and the token, as two values.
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

    /// Whether an access token (the `access-tokens` feature) signed the
    /// request in, and not a session. There is then no session to sign
    /// out. The `exchange` handler refuses such a request, so that a token
    /// cannot buy a newer one.
    ///
    /// ```
    /// use sokkel_accounts::axum::SignedIn;
    ///
    /// fn by_session(signed_in: &SignedIn<u64>) -> bool {
    ///     !signed_in.is_access_token()
    /// }
    /// ```
    pub fn is_access_token(&self) -> bool {
        self.access
    }
}

impl<S> FromRequestParts<S> for SignedIn<S::Account>
where
    S: Authenticator,
{
    type Rejection = Problem;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Problem> {
        let headers = &parts.headers;
        #[cfg(feature = "access-tokens")]
        if let Some(bearer) = bearer_token(headers).filter(|t| crate::access::looks_like_jws(t))
            && let Some(verified) = state.access_token(bearer)
        {
            return Ok(SignedIn {
                account: verified?,
                token: SessionToken::from(bearer),
                access: true,
            });
        }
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
            access: false,
        })
    }
}

/// The token in the `Authorization: Bearer <token>` header of a request,
/// trimmed. None if there is no such header.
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

/// The value of the cookie `name` in the `Cookie` headers of a request.
/// None if there is no such cookie.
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

    /// The refusals are problems with stable codes. Failures are
    /// `500 internal`: their cause is logged and not sent. The problem of
    /// a lockout says in its message how long to wait. If a server wants a
    /// `Retry-After` header, it must read the time from the error before
    /// the conversion.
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

#[cfg(feature = "access-tokens")]
mod access {
    use axum::http::StatusCode;
    use sokkel_problems::Problem;

    use crate::Role;
    use crate::access::{Claims, IssueError, VerifyError};

    impl<R: Role> Claims<R> {
        /// [`Problem::forbidden`] (403, `forbidden`) unless the token's
        /// roles allow what `role` may do.
        ///
        /// ```
        /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        /// # enum Access { Member, Admin }
        /// # impl sokkel_accounts::Role for Access {
        /// #     const ALL: &'static [Access] = &[Access::Member, Access::Admin];
        /// #     fn name(self) -> &'static str { match self { Access::Member => "member", Access::Admin => "admin" } }
        /// # }
        /// use sokkel_accounts::access::Claims;
        /// use sokkel_accounts::axum::SignedIn;
        /// use sokkel_problems::Problem;
        ///
        /// async fn admin_only(signed_in: SignedIn<Claims<Access>>) -> Result<&'static str, Problem> {
        ///     signed_in.account.require(Access::Admin)?; // 403 otherwise
        ///     Ok("welcome")
        /// }
        /// ```
        pub fn require(&self, role: R) -> Result<(), Problem> {
            if self.may(role) {
                Ok(())
            } else {
                Err(Problem::forbidden())
            }
        }
    }

    /// The answer is `401`. An expired token is `token_expired`, so the
    /// client knows to get a new one. Every other refusal is
    /// `unauthorized`, and says no more about the reason.
    ///
    /// ```
    /// use sokkel_accounts::access::VerifyError;
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::from(VerifyError::Expired);
    /// assert_eq!((problem.status().as_u16(), problem.code()), (401, "token_expired"));
    /// assert_eq!(Problem::from(VerifyError::Signature).code(), "unauthorized");
    /// ```
    impl From<VerifyError> for Problem {
        fn from(error: VerifyError) -> Problem {
            match error {
                VerifyError::Expired => {
                    Problem::new(StatusCode::UNAUTHORIZED, "token_expired", error.to_string())
                }
                _ => Problem::unauthorized(),
            }
        }
    }

    /// The refusals are `400` with stable codes (`unknown_audience`,
    /// `bad_lifetime`). The failures are `500 internal`: their cause is
    /// logged and not sent.
    ///
    /// ```
    /// use sokkel_accounts::access::IssueError;
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::from(IssueError::UnknownAudience("billing".into()));
    /// assert_eq!((problem.status().as_u16(), problem.code()), (400, "unknown_audience"));
    /// ```
    impl From<IssueError> for Problem {
        fn from(error: IssueError) -> Problem {
            let detail = error.to_string();
            match error {
                IssueError::UnknownAudience(_) => Problem::bad_request("unknown_audience", detail),
                IssueError::Lifetime(_) => Problem::bad_request("bad_lifetime", detail),
                error => Problem::internal().with_cause(error),
            }
        }
    }
}
