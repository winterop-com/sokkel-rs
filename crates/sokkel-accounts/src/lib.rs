//! Accounts for HTTP services: who a person is, how they prove it, how
//! long they stay signed in, and what they may do.
//!
//! The rules are in the core of the crate, with no I/O:
//!
//! - email addresses, checked and normalized
//! - password rules and argon2id hashing
//! - opaque session tokens, of which only a hash is stored
//! - how long a session lasts
//! - a lockout for repeated wrong passwords
//! - role sets over the application's own role type
//! - the setup code of a first-run claim
//!
//! Features add more:
//!
//! - With `postgres`, the crate keeps accounts and sessions in its own
//!   tables and runs the flows on them.
//! - With `axum`, a handler takes the signed-in account as an extractor.
//! - With `access-tokens`, one service issues short-lived signed access
//!   tokens that other services check without storage.
//!
//! Contents:
//!
//! - [Quick start](#quick-start)
//! - [Emails](#emails)
//! - [Passwords](#passwords)
//! - [Sessions](#sessions)
//! - [Sign-in lockout](#sign-in-lockout)
//! - [Roles](#roles)
//! - [The first-run claim](#the-first-run-claim)
//! - [Storage in Postgres](#storage-in-postgres)
//! - [Axum](#axum)
//! - [Cookies and cross-site requests](#cookies-and-cross-site-requests)
//! - [Access tokens](#access-tokens)
//! - [Security notes](#security-notes)
//! - [Features](#features)
//! - [Not included](#not-included)
//!
//! Runnable programs are in the crate's `examples/` directory:
//!
//! - `cargo run --example rules`: the rules, with no database.
//! - `cargo run --example sign_in`: an axum server with sign-up, sign-in,
//!   a protected route and the lockout. `DATABASE_URL` must point at a
//!   database that it may create tables in.
//! - `access_tokens` (with `--features access-tokens`): a central and a
//!   regional service that exchange and take access tokens, and the
//!   rotation of a key.
//! - `access_keys` (with `--features access-tokens`): a new signing key,
//!   or the public key of the key in use.
//!
//! # Quick start
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
//! # sokkel_accounts::doc_support::with_database(|pool| async move {
//! use sokkel_accounts::postgres::{Accounts, Error, MIGRATOR};
//! use sokkel_accounts::{Role, RoleSet};
//!
//! /// What an account may do: the application's own roles.
//! #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
//! enum Access {
//!     Member,
//!     Admin,
//! }
//!
//! impl Role for Access {
//!     const ALL: &'static [Access] = &[Access::Member, Access::Admin];
//!
//!     fn name(self) -> &'static str {
//!         match self {
//!             Access::Member => "member",
//!             Access::Admin => "admin",
//!         }
//!     }
//!
//!     // An admin may do what a member may.
//!     fn implies(self, other: Access) -> bool {
//!         self == other || self == Access::Admin
//!     }
//! }
//!
//! // Once, at start-up: the tables.
//! MIGRATOR.run(&pool).await?;
//! let accounts = Accounts::<Access>::new(pool);
//!
//! // Sign up: an account, and a session on this device.
//! let new = accounts
//!     .sign_up("ada@example.org", "correct horse battery", RoleSet::new([Access::Member]), "Firefox on a Mac")
//!     .await?;
//! let token = new.token; // send it to the client, once
//!
//! // Each request: the token back to who is asking.
//! let caller = accounts.authenticate(token.as_str()).await?.expect("a live session");
//! assert!(caller.may(Access::Member));
//! assert!(!caller.may(Access::Admin));
//!
//! // Sign in elsewhere; a wrong password says nothing about which part was wrong.
//! let wrong = accounts.sign_in("ada@example.org", "wrong", "Phone").await;
//! assert!(matches!(wrong, Err(Error::BadCredentials)));
//! let phone = accounts.sign_in("ADA@example.org", "correct horse battery", "Phone").await?;
//!
//! // Sign out, here or everywhere.
//! accounts.sign_out(phone.token.as_str()).await?;
//! accounts.sign_out_everywhere(caller.account).await?;
//! assert!(accounts.authenticate(token.as_str()).await?.is_none());
//! # Ok(()) }).await }
//! ```
//!
//! # Emails
//!
//! [`Email::parse`] trims an address and checks its shape: a name, an `@`
//! and a domain with a dot, at most 254 bytes. It refuses control
//! characters, and spaces inside. It does not check that mail reaches the
//! address. [`Email::parse_stored`] reads the address of an account that
//! exists, which an earlier version accepted by weaker rules.
//!
//! The address is kept as typed, to show to its owner. Beside it is its
//! [normalized](Email::normalized) form (lower case). Equality uses that
//! form, and storage keeps it unique: `Ada@Example.org` and
//! `ada@example.org` are one account.
//!
//! ```
//! use sokkel_accounts::Email;
//!
//! let email = Email::parse(" Ada@Example.org ")?;
//! assert_eq!((email.as_str(), email.normalized()), ("Ada@Example.org", "ada@example.org"));
//! assert!(Email::parse("not an address").is_err());
//! # Ok::<(), sokkel_accounts::EmailError>(())
//! ```
//!
//! # Passwords
//!
//! A new password must obey the [`PasswordRules`]: at least 10 characters
//! and at most 1024 bytes by default. There is no rule about kinds of
//! characters, as NIST SP 800-63B advises. The rules make a [`Password`],
//! whose `Debug` hides it.
//!
//! A [`HashingPolicy`] hashes it with argon2id and a random salt. The hash
//! is a PHC string that records its own parameters: 64 MiB of memory, 3
//! passes and 1 lane by default. [`hash_password`] uses the default.
//!
//! [`verify_password`] checks a candidate against such a string with the
//! parameters that it records. Thus hashes made under other policies
//! continue to verify. [`HashingPolicy::needs_rehash`] says when a hash is
//! weaker than the policy (less memory or fewer passes). Hash such a
//! password again after it verifies. A stronger hash is kept.
//!
//! ```
//! use sokkel_accounts::{HashingPolicy, PasswordRules, verify_password};
//!
//! let rules = PasswordRules::default();
//! assert!(rules.check("hunter2").is_err());
//! let password = rules.check("correct horse battery")?;
//!
//! let policy = HashingPolicy::default(); // argon2id, 64 MiB, 3 passes, 1 lane
//! let stored = policy.hash(password.reveal())?; // "$argon2id$v=19$m=65536,t=3,p=1$..."
//! assert!(verify_password("correct horse battery", &stored));
//! assert!(!verify_password("correct horse", &stored));
//! assert!(!policy.needs_rehash(&stored));
//!
//! // A hash made under the default up to 0.4.1 (19 MiB, 2 passes) still
//! // verifies, and is weaker than the policy now.
//! let earlier = HashingPolicy::new(19 * 1024, 2, 1).hash("correct horse battery")?;
//! assert!(verify_password("correct horse battery", &earlier));
//! assert!(policy.needs_rehash(&earlier));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A hash or a verification takes about 100 ms and fills the policy's
//! memory, on purpose. An async server must run them off its request
//! threads (`spawn_blocking`), and only a limited number at the same time.
//! The `postgres` flows do this. They run at most
//! [`max_concurrent`](HashingPolicy::max_concurrent) at the same time, and
//! the rest wait their turn. The default is the machine's threads, at most
//! 4.
//!
//! [`postgres::Accounts`] hashes under its [hashing
//! policy](postgres::Accounts::with_hashing_policy). If the stored hash is
//! weaker than the policy, a sign-in stores a new hash of the password.
//! Thus a stronger policy, also a new default, reaches each account at its
//! next sign-in. Accounts that do not sign in keep their old hash, which
//! continues to verify.
//!
//! # Sessions
//!
//! A session is a random [`SessionToken`] (256 bits, as 64 hexadecimal
//! characters). The client sends it with each request, as
//! `Authorization: Bearer <token>` or in a cookie. The client gets it
//! once. Storage keeps only its [`TokenHash`] (SHA-256), and finds the
//! session by it.
//!
//! Sign-out deletes the session at once. A JWT is different: it stays good
//! until it expires. The [access tokens](#access-tokens) of the
//! `access-tokens` feature are such signed tokens, and for that reason
//! they last only minutes.
//!
//! A [`SessionPolicy`] says how long a session lasts. The session lapses
//! after an idle time without use (30 days by default). Each use renews it
//! (sliding expiry). The policy can also end a session at a maximum age,
//! however much it is used. To save a write per request, the policy can
//! record a use only when the last recorded use is older than an interval.
//!
//! Some servers look up a session again by themselves, as behind an open
//! connection. They do so without a renewal (`check_session`, with the
//! `postgres` feature).
//!
//! ```
//! use std::time::Duration;
//! use chrono::{TimeDelta, Utc};
//! use sokkel_accounts::{SessionPolicy, SessionToken, TokenHash};
//!
//! let token = SessionToken::generate();
//! let stored: TokenHash = token.hash(); // keep this, send `token.as_str()`
//! assert_eq!(SessionToken::from(token.as_str()).hash(), stored);
//!
//! let policy = SessionPolicy::default(); // 30 days idle
//! let opened = Utc::now();
//! assert!(!policy.lapsed(opened, opened, opened + TimeDelta::days(30)));
//! assert!(policy.lapsed(opened, opened, opened + TimeDelta::days(31)));
//! ```
//!
//! # Sign-in lockout
//!
//! A [`Lockout`] counts failures per key in memory. Its [`LockoutPolicy`]
//! sets the limit: 5 failures within a window of 15 minutes by default. A
//! key with that many failures within the window is locked until the
//! oldest of them is a window old. A success clears the key.
//!
//! The key of a sign-in is the normalized email. It is not the address
//! that the request came from, because it is cheap to guess from many
//! addresses. This has a known cost: a person who sends wrong passwords on
//! purpose can keep the owner of an account out for a while.
//!
//! ```
//! use std::time::{Duration, Instant};
//! use sokkel_accounts::{Email, Lockout, LockoutPolicy};
//!
//! let lockout = Lockout::new(LockoutPolicy::new(3, Duration::from_secs(600)));
//! let key = Email::normalize("Ada@Example.org");
//! let start = Instant::now();
//! for _ in 0..3 {
//!     lockout.record_failure_at(&key, start);
//! }
//! assert_eq!(lockout.retry_after_at(&key, start), Some(Duration::from_secs(600)));
//! assert!(!lockout.is_locked_at(&key, start + Duration::from_secs(600)));
//! ```
//!
//! If tries can arrive at the same time, call
//! [`attempt`](Lockout::attempt) before the work that checks a try. It
//! checks the key and counts the try in one step. Its [`Attempt`] takes
//! how the try ended. Sign-in does this.
//!
//! # Roles
//!
//! The application defines its roles as a type that implements [`Role`].
//! Each role has a stable name, and the type says which roles imply which
//! (an administrator that may act as anyone). A [`RoleSet`] holds the
//! roles of an account, each once, in order. `grant` and `revoke` change
//! it. An ability check asks it one question: [`allows`](RoleSet::allows).
//! The application's own checks decide what each role may do.
//!
//! ```
//! use sokkel_accounts::{Role, RoleSet};
//!
//! #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
//! enum Access { Reader, Writer, Owner }
//!
//! impl Role for Access {
//!     const ALL: &'static [Access] = &[Access::Reader, Access::Writer, Access::Owner];
//!     fn name(self) -> &'static str {
//!         match self { Access::Reader => "reader", Access::Writer => "writer", Access::Owner => "owner" }
//!     }
//!     fn implies(self, other: Access) -> bool {
//!         self == other || self == Access::Owner || (self == Access::Writer && other == Access::Reader)
//!     }
//! }
//!
//! let mut roles = RoleSet::new([Access::Reader]);
//! assert!(!roles.allows(Access::Writer));
//! roles.grant(Access::Writer);
//! assert!(roles.allows(Access::Writer));
//! roles.revoke(Access::Reader);
//! assert!(roles.allows(Access::Reader), "a writer may read");
//! assert_eq!(roles.names(), ["writer"]);
//! ```
//!
//! # The first-run claim
//!
//! A fresh installation has no accounts, so no person can sign in before
//! the first administrator exists. A [`SetupCode`] is made at start-up and
//! printed where only the operator can read it (the log). The person who
//! has it can claim the installation, once. A stranger who reaches the
//! server first cannot.
//!
//! Typed codes are compared without case, spaces or dashes, in constant
//! time. Wrong codes count against one lockout key for the whole server.
//!
//! ```
//! use sokkel_accounts::SetupCode;
//!
//! let code = SetupCode::generate(); // such as K7QM-2XPA-9TRD
//! assert!(code.matches(&code.as_str().to_lowercase().replace('-', " ")));
//! ```
//!
//! # Storage in Postgres
//!
//! The `postgres` feature (on by default) adds [`postgres::Accounts`]. It
//! has the pool, the policies and the lockouts, and the flows on three
//! tables. [`postgres::MIGRATOR`] makes the tables. It records what it ran
//! in its own history table, `_sokkel_accounts_migrations`. Thus it does
//! not collide with the application's migrations. The tables are:
//!
//! - `sokkel_accounts`: id (UUID v7), the email as typed and its unique
//!   normalized key, the password's argon2id hash, the role names, and
//!   when it was made.
//! - `sokkel_account_sessions`: the token's SHA-256, the account, the
//!   device's label, and when the session opened and was last used.
//! - `sokkel_accounts_claim`: one row once the installation is claimed.
//!
//! An application keeps its other data about an account (a name, a
//! profile) in its own tables, which refer to `sokkel_accounts (id)`.
//! [`sign_up_in`](postgres::Accounts::sign_up_in) writes the account and
//! those rows in one transaction.
//!
//! The flows are:
//!
//! - [`sign_up`](postgres::Accounts::sign_up)
//! - [`sign_in`](postgres::Accounts::sign_in), with the lockout
//! - [`authenticate`](postgres::Accounts::authenticate): from a token to a
//!   [`Caller`](postgres::Caller). It renews the session.
//! - [`sign_out`](postgres::Accounts::sign_out) and
//!   [`sign_out_everywhere`](postgres::Accounts::sign_out_everywhere)
//! - [`grant`](postgres::Accounts::grant),
//!   [`revoke`](postgres::Accounts::revoke) and
//!   [`set_roles`](postgres::Accounts::set_roles)
//! - [`claim`](postgres::Accounts::claim)
//! - [`sweep_sessions`](postgres::Accounts::sweep_sessions), to delete
//!   lapsed sessions from time to time
//!
//! Refusals are [`postgres::Error`]s with stable meanings.
//!
//! # Axum
//!
//! The `axum` feature (on by default) adds [`axum::SignedIn`], an
//! extractor for the signed-in account. It reads a bearer token, or the
//! session cookie that the state names. It then asks the state's
//! [`Authenticator`](axum::Authenticator). [`postgres::Accounts`] is one.
//!
//! A request without a live session gets `401 unauthorized` as an RFC 9457
//! problem (`sokkel-problems`). Every [`postgres::Error`] converts to a
//! problem with a stable code: `bad_email`, `weak_password`,
//! `email_taken`, `bad_credentials`, `locked_out`, `bad_setup_code`,
//! `too_many_tries` or `claimed`.
//! [`Caller::require`](postgres::Caller::require) answers `403 forbidden`
//! for a role that the caller does not have.
//!
//! ```
//! # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
//! # enum Access { Member, Admin }
//! # impl sokkel_accounts::Role for Access {
//! #     const ALL: &'static [Access] = &[Access::Member, Access::Admin];
//! #     fn name(self) -> &'static str { match self { Access::Member => "member", Access::Admin => "admin" } }
//! # }
//! use axum::{Router, routing::get};
//! use sokkel_accounts::axum::SignedIn;
//! use sokkel_accounts::postgres::{Accounts, Caller};
//! use sokkel_problems::Problem;
//!
//! async fn admin_only(signed_in: SignedIn<Caller<Access>>) -> Result<&'static str, Problem> {
//!     signed_in.account.require(Access::Admin)?;
//!     Ok("welcome")
//! }
//!
//! fn router(accounts: Accounts<Access>) -> Router {
//!     Router::new().route("/admin", get(admin_only)).with_state(accounts)
//! }
//! ```
//!
//! An application with its own storage implements
//! [`Authenticator`](axum::Authenticator) for its state, and uses the same
//! extractor.
//!
//! # Cookies and cross-site requests
//!
//! An `HttpOnly` cookie can carry a session, instead of a token that the
//! page keeps. A script injected into the page cannot read it
//! (`@winterop-com/sokkel-api`'s `cookieSession`). But a browser sends a
//! cookie with every request to its server, whatever page caused it. Thus
//! a form on another site that posts to the API carries the session too.
//! **A server that accepts a session cookie must guard against requests
//! from other sites.** The `axum` feature has the parts:
//!
//! - [`axum::SessionCookie`] says which cookie has the session of a
//!   request. It makes the `Set-Cookie` headers that keep and end it:
//!   `HttpOnly`, `SameSite`, `Path`, a long `Max-Age`, and `Secure` as set
//!   or as the request came.
//!   - By default, a cookie counts only on a request that names its client
//!     in a header (`X-Client: web`). That name picks the cookie
//!     (`session_web`), so each app in one browser keeps its own session.
//!   - A page on another site cannot send that header unless the server
//!     consents to its script (CORS). Thus a request that it forges
//!     carries no session.
//!   - [`hand_over`](axum::SessionCookie::hand_over) puts a new session in
//!     the cookie for a request that names its client. For a request that
//!     does not (a script), it leaves the token in the answer.
//!   - [`clear`](axum::SessionCookie::clear) ends the cookie on sign-out.
//!   - If a bearer token is sent, it comes before any cookie.
//! - [`axum::CrossSiteGuard`] is a tower layer.
//!   - It refuses with `403 cross_site` a request that another site
//!     caused, if the request may change something and carries no bearer
//!     token. Such a request can use the cookie, or open a session
//!     (sign-in). `Sec-Fetch-Site` shows it, or an `Origin` that is not
//!     the host.
//!   - It refuses another site's CORS preflights, and any answer that
//!     grants that site credentials.
//!   - It refuses a WebSocket handshake whose `Origin` is not its `Host`.
//!   - Optionally (`strict`), it refuses every request from another site.
//!     It still permits a link followed to a page: a top-level navigation
//!     by `GET`, whose answer that site cannot read.
//!   - Optionally, it refuses any `Host` that is not on a list (`421`,
//!     against DNS rebinding). With `allowed_hosts`, an empty list serves
//!     any host. With `only_hosts`, an empty list serves none.
//!   - Optionally, it sends `Cross-Origin-Resource-Policy: same-origin`.
//!   - To be strict about the API alone, layer a strict guard on its
//!     router.
//! - [`allowed_origins`](axum::CrossSiteGuard::allowed_origins) names
//!   origins on other sites that count as the server's own. These are
//!   pages of its apps that are served elsewhere, and that CORS lets call
//!   the API.
//!   - A request whose `Origin` is on the list passes every check, as a
//!     request from the server's own site does. Thus a page there that is
//!     signed out, and has no bearer token to send, can still post.
//!   - The match is exact on scheme, host and port. It ignores case, and a
//!     default port is the same as no port.
//!   - An entry that is not an origin is refused when the guard is built
//!     ([`BadOrigin`](axum::BadOrigin)). The list is empty by default.
//!   - **List only origins that you trust like your own pages.** A browser
//!     may also send the server's cookies with their requests, as
//!     `SameSite` allows.
//! - [`SessionCookie::handshake_token`](axum::SessionCookie::handshake_token)
//!   takes the cookie on a WebSocket handshake only when its `Origin`
//!   names its `Host`.
//!
//! The two guards work together. The client header keeps the cookie off
//! any request that another site forges. The guard refuses such a request,
//! if the browser sends fetch metadata. It also does so for a cookie that
//! counts without a header.
//!
//! Both guards hold only while the API gives no other site CORS consent.
//! **Never add a permissive CORS layer** (one that allows any origin, or
//! credentials) in front of routes that read the cookie. The guard refuses
//! the combination that it can see. Add the guard after any CORS layer, so
//! that a preflight reaches the guard first.
//!
//! A proxy in front of the server must pass `Host` on as the browser sent
//! it. If it does not, WebSocket handshakes are refused. This includes the
//! proxy of a development server (Vite's `changeOrigin` must be off).
//!
//! ```
//! # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
//! # enum Access { Member }
//! # impl sokkel_accounts::Role for Access {
//! #     const ALL: &'static [Access] = &[Access::Member];
//! #     fn name(self) -> &'static str { "member" }
//! # }
//! use axum::extract::State;
//! use axum::http::{HeaderMap, StatusCode};
//! use axum::routing::{get, post};
//! use axum::{Json, Router};
//! use sokkel_accounts::axum::{Authenticator, CrossSiteGuard, SameSite, SessionCookie, SetCookie, SignedIn};
//! use sokkel_accounts::postgres::{Accounts, Caller};
//! use sokkel_problems::Problem;
//!
//! #[derive(Clone)]
//! struct App {
//!     accounts: Accounts<Access>,
//!     cookie: SessionCookie,
//! }
//!
//! impl Authenticator for App {
//!     type Account = Caller<Access>;
//!
//!     async fn authenticate(&self, token: &str) -> Result<Option<Caller<Access>>, Problem> {
//!         Ok(self.accounts.authenticate(token).await?)
//!     }
//!
//!     fn session_cookie(&self) -> Option<&SessionCookie> {
//!         Some(&self.cookie)
//!     }
//! }
//!
//! #[derive(serde::Deserialize)]
//! struct Credentials { email: String, password: String }
//!
//! /// The token in the client's cookie, or, for a request naming no
//! /// client, in the answer.
//! async fn sign_in(
//!     State(app): State<App>,
//!     headers: HeaderMap,
//!     Json(body): Json<Credentials>,
//! ) -> Result<(SetCookie, Json<Option<String>>), Problem> {
//!     let new = app.accounts.sign_in(&body.email, &body.password, "").await?;
//!     let (cookie, token) = app.cookie.hand_over(&headers, new.token);
//!     Ok((cookie, Json(token.map(|t| t.into_string()))))
//! }
//!
//! async fn sign_out(
//!     State(app): State<App>,
//!     headers: HeaderMap,
//!     signed_in: SignedIn<Caller<Access>>,
//! ) -> Result<(SetCookie, StatusCode), Problem> {
//!     app.accounts.sign_out(signed_in.token().as_str()).await?;
//!     Ok((app.cookie.clear(&headers), StatusCode::NO_CONTENT))
//! }
//!
//! fn router(accounts: Accounts<Access>) -> Router {
//!     let cookie = SessionCookie::new("session").path("/api").same_site(SameSite::Strict);
//!     let api = Router::new()
//!         .route("/sign-in", post(sign_in))
//!         .route("/sign-out", post(sign_out))
//!         .with_state(App { accounts, cookie })
//!         .layer(CrossSiteGuard::new());
//!     Router::new().nest("/api", api)
//! }
//! ```
//!
//! # Access tokens
//!
//! Some applications have one central service (accounts, sign-in,
//! sessions) and several services with databases of their own. These
//! services must know who is signed in, but not ask the central service on
//! each request. The `access-tokens` feature adds [`access`]:
//!
//! - The [`access::Issuer`] of the central service holds an Ed25519
//!   [`SigningKey`](access::SigningKey), from the environment or a secret
//!   store. It also holds a list of the audiences (services) that it
//!   issues for. It turns a signed-in session into an
//!   [`AccessToken`](access::AccessToken) for one audience. The token is
//!   good for a few minutes: 5 by default, at most 60.
//! - The token is a compact JWS signed with EdDSA. Its header names the
//!   key (`kid`). Its claims name:
//!   - the account (`sub`), its email, display name and roles
//!   - its phone number (`phone_number`), if the application gives one
//!   - the issuer (`iss`) and the audience (`aud`)
//!   - when it was issued and when it expires (`iat`, `nbf`, `exp`)
//! - The [`access::Verifier`] of each other service holds the issuer's
//!   public keys, by key id. It checks a token's signature, issuer,
//!   audience and times, with no storage and no call to the central
//!   service. It answers the token's [`Claims`](access::Claims), or a
//!   [`VerifyError`](access::VerifyError) that names the check that
//!   failed.
//!
//! With `axum`, [`SignedIn`](axum::SignedIn) takes an access token sent as
//! `Authorization: Bearer <token>` the same way as a session. The state's
//! [`Authenticator::access_token`](axum::Authenticator::access_token) must
//! check it. The handler gets the account and checks roles as before. A
//! state takes:
//!
//! - **sessions only**: leave `access_token` out, as in every state
//!   written before it.
//! - **access tokens only**: `authenticate` answers `Ok(None)`, and
//!   `access_token` asks the verifier. This is for a service with no
//!   accounts of its own.
//! - **both**: each does its part. A bearer token shaped as a JWS (three
//!   parts, two dots) goes to `access_token`. A session token never has
//!   that shape.
//!
//! On the central service, the [`exchange`](axum::exchange) handler trades
//! the session of the request (a bearer session token or the cookie) for a
//! token. The token is for the audience that the body names. The handler
//! refuses:
//!
//! - an audience that the issuer does not know (`400 unknown_audience`)
//! - a request without a session (`401`)
//! - a request signed in by an access token, so that a token cannot buy a
//!   newer one
//!
//! ```
//! # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
//! # enum Access { Member, Admin }
//! # impl sokkel_accounts::Role for Access {
//! #     const ALL: &'static [Access] = &[Access::Member, Access::Admin];
//! #     fn name(self) -> &'static str { match self { Access::Member => "member", Access::Admin => "admin" } }
//! # }
//! use std::sync::Arc;
//!
//! use axum::{Router, routing::{get, post}};
//! use sokkel_accounts::access::{
//!     Claims, Issuer, KeyError, PUBLIC_KEYS_VAR, PublicKey, SIGNING_KEY_VAR, SigningKey, Subject,
//!     Verifier, VerifyError,
//! };
//! use sokkel_accounts::axum::{Authenticator, Exchange, SignedIn, exchange};
//! use sokkel_accounts::postgres::{Accounts, Caller};
//! use sokkel_problems::Problem;
//!
//! // The central service: sessions, and the issuer.
//! #[derive(Clone)]
//! struct Central {
//!     accounts: Accounts<Access>,
//!     issuer: Arc<Issuer>,
//! }
//!
//! impl Authenticator for Central {
//!     type Account = Caller<Access>;
//!
//!     async fn authenticate(&self, token: &str) -> Result<Option<Caller<Access>>, Problem> {
//!         Ok(self.accounts.authenticate(token).await?)
//!     }
//! }
//!
//! impl Exchange for Central {
//!     type Role = Access;
//!
//!     fn issuer(&self) -> &Issuer {
//!         &self.issuer
//!     }
//!
//!     async fn subject(&self, caller: &Caller<Access>) -> Result<Option<Subject<Access>>, Problem> {
//!         let account = self.accounts.account(caller.account).await?;
//!         Ok(account.map(Subject::from)) // .with_name(..) from the application's tables
//!     }
//! }
//!
//! fn central(accounts: Accounts<Access>) -> Result<Router, KeyError> {
//!     let key = SigningKey::from_env(SIGNING_KEY_VAR)?;
//!     let issuer = Issuer::new(key, "https://accounts.example.org", ["orders-eu", "orders-us"]);
//!     Ok(Router::new()
//!         .route("/access-token", post(exchange::<Central>))
//!         .with_state(Central { accounts, issuer: Arc::new(issuer) }))
//! }
//!
//! // A regional service: its own database, no sessions, the public keys.
//! #[derive(Clone)]
//! struct Orders {
//!     verifier: Arc<Verifier>,
//! }
//!
//! impl Authenticator for Orders {
//!     type Account = Claims<Access>;
//!
//!     async fn authenticate(&self, _session: &str) -> Result<Option<Claims<Access>>, Problem> {
//!         Ok(None) // no sessions here
//!     }
//!
//!     fn access_token(&self, token: &str) -> Option<Result<Claims<Access>, VerifyError>> {
//!         Some(self.verifier.verify(token))
//!     }
//! }
//!
//! async fn my_orders(signed_in: SignedIn<Claims<Access>>) -> Result<String, Problem> {
//!     signed_in.account.require(Access::Member)?;
//!     Ok(format!("the orders of {}", signed_in.account.email))
//! }
//!
//! fn orders() -> Result<Router, KeyError> {
//!     let keys = PublicKey::list_from_env(PUBLIC_KEYS_VAR)?;
//!     let verifier = Verifier::new("https://accounts.example.org", "orders-eu").with_keys(keys);
//!     Ok(Router::new()
//!         .route("/orders", get(my_orders))
//!         .with_state(Orders { verifier: Arc::new(verifier) }))
//! }
//! ```
//!
//! **Signing out** ends the session at once, but a token that is already
//! issued is good until it expires. Nothing recalls it, because no service
//! asks the central one. Keep lifetimes to a few minutes. Then a
//! signed-out client, or an account whose roles were taken, loses access
//! within them. A client must ask for a new token when it gets
//! `401 token_expired`.
//!
//! **Keys** are base64url text. They come from the environment or a secret
//! store, never from a file in a repository. By convention, the central
//! service uses `ACCESS_TOKEN_SIGNING_KEY` ([`access::SIGNING_KEY_VAR`]),
//! and the others use `ACCESS_TOKEN_PUBLIC_KEYS`
//! ([`access::PUBLIC_KEYS_VAR`]).
//! `cargo run -p sokkel-accounts --example access_keys --features access-tokens`
//! makes a key and prints it with its public key and key id.
//!
//! **To rotate** the key:
//!
//! 1. Add the new public key to every verifier.
//! 2. Switch the issuer to the new key.
//! 3. Wait until the last token that the old key signed has expired (at
//!    most an hour later).
//! 4. Remove the old public key.
//!
//! # Security notes
//!
//! - **Passwords** are hashed with argon2id and a random 16-byte salt per
//!   hash. The default is 64 MiB, three passes and one lane, above OWASP's
//!   minimum of 19 MiB and two passes. Only the hash is stored.
//!   Verification compares in constant time (the comparison of the
//!   `argon2` crate).
//! - **Timing of sign-in:** an email with no account is refused after the
//!   same argon2 work as a wrong password under the [`HashingPolicy`]
//!   ([`verify_or_dummy`](HashingPolicy::verify_or_dummy)). Thus timing
//!   does not tell which emails have accounts. The refusal never says
//!   which part was wrong. There is one exception: an account whose hash
//!   was made under another policy (an earlier default). It is refused in
//!   the time of that policy until its next sign-in hashes the password
//!   again. Until then, timing can tell such an account from no account.
//! - **Hashing's memory is bounded.** Each hash or verification fills the
//!   policy's memory (64 MiB by default) while it runs. The `postgres`
//!   flows run at most [`max_concurrent`](HashingPolicy::max_concurrent)
//!   at the same time (4 at most by default, so 256 MiB), and queue the
//!   rest. Thus many sign-ins at the same time wait their turn, and do not
//!   use up the memory.
//! - **Session tokens** are 256 bits from the operating system's
//!   randomness through a cryptographic generator. Only their SHA-256 is
//!   stored, so a copy of the database holds no working token. A session
//!   is found by a lookup of its hash, so no secret is compared byte by
//!   byte. A fast hash is sufficient, because a 256-bit random token
//!   cannot be guessed from it.
//! - **Setup codes** (60 bits) are compared in constant time and are
//!   guarded by the lockout.
//! - **Access tokens** are signed with Ed25519 (`ed25519-dalek`, strict
//!   verification: no malleable signatures, no weak keys).
//!   - A verifier accepts only `EdDSA`. Thus `none` and `HS256` (keyed
//!     with the public key) are refused before any key is used.
//!   - It reads the claims only after the signature holds. Tokens over 4
//!     KiB are not read.
//!   - The signing key prints as `hidden`, is zeroed when dropped, and
//!     never leaves the issuing service. A verifier holds public keys
//!     only. Thus an attacker who breaks into a regional service cannot
//!     make tokens.
//!   - A token is good until it expires, whatever happens to the session:
//!     see [access tokens](#access-tokens).
//! - **What is hashed:** passwords (argon2id) and session tokens
//!   (SHA-256). **What is stored in the clear:** emails, role names,
//!   session labels and times.
//! - **What is logged:** this crate logs nothing, with one exception. The
//!   conversion of a server error to a problem logs its cause (a database
//!   error). The cause holds no password or token: queries bind them as
//!   parameters, which sqlx does not put in its errors.
//!   - [`Password`], [`SessionToken`] and [`SetupCode`] print as `hidden`
//!     with `Debug` and have no `Display`. With `access-tokens`, the same
//!     is true of the signing key and access tokens. Thus they do not get
//!     into a log by accident.
//!   - Never log the `Authorization` or `Cookie` header of a request, or
//!     the body of a sign-in.
//! - **Lockout counts are per process.** With several instances, a person
//!   who guesses across them gets that many more tries. The counts are
//!   lost on a restart.
//! - **Cookies**, if used, are set by [`axum::SessionCookie`] (`HttpOnly`,
//!   `SameSite=Lax` or `Strict`, `Secure` over HTTPS). They are guarded by
//!   [`axum::CrossSiteGuard`]: see [cookies and cross-site
//!   requests](#cookies-and-cross-site-requests). Do not use `GET` for
//!   requests that change things, because the guard lets `GET` through.
//!   Never answer a request of another site with CORS consent.
//!
//! # Features
//!
//! | Feature | Default | What it adds |
//! |---|---|---|
//! | `postgres` | yes | [`postgres`]: the tables, their migrations and the flows on them (sqlx, tokio, uuid) |
//! | `axum` | yes | [`axum`]: the [`SignedIn`](axum::SignedIn) extractor, the [`SessionCookie`](axum::SessionCookie), the [`CrossSiteGuard`](axum::CrossSiteGuard) layer, and problems for the flows' errors (axum, sokkel-problems, tower) |
//! | `access-tokens` | no | `access`: the issuer, the verifier and the keys of signed access tokens; with `axum`, access tokens in [`SignedIn`](axum::SignedIn) and the `exchange` handler (ed25519-dalek, base64, serde_json, uuid) |
//!
//! Without any feature, the crate has only the rules, with no I/O.
//!
//! # Not included
//!
//! - **A change or reset of a password**, and **the verification of an
//!   email**: they need mail, and a token flow of their own.
//! - **A way to disable an account**, other than to end its sessions and
//!   take its roles.
//! - **A list of the sessions of an account**, to end one by one.
//! - **Multi-factor sign-in**, passkeys and sign-in with other providers.
//! - **A lockout shared between processes** (in the database or a cache).
//! - **A way to recall an access token** before it expires (a list of
//!   revoked tokens that every service must ask).
//! - **Refresh tokens**, and a JWKS endpoint that publishes the public
//!   keys. The services get the public keys as settings.

#![warn(missing_docs)]

#[cfg(feature = "access-tokens")]
pub mod access;
#[cfg(any(feature = "postgres", feature = "access-tokens"))]
mod account_id;
#[cfg(feature = "axum")]
pub mod axum;
mod email;
mod lockout;
pub mod password;
#[cfg(feature = "postgres")]
pub mod postgres;
mod role;
pub mod session;
mod setup;

#[cfg(feature = "postgres")]
#[doc(hidden)]
pub mod doc_support;

#[cfg(any(feature = "postgres", feature = "access-tokens"))]
pub use account_id::AccountId;
pub use email::{Email, EmailError};
pub use lockout::{Attempt, Lockout, LockoutPolicy};
pub use password::{
    HashError, HashingPolicy, Password, PasswordError, PasswordRules, hash_password, needs_rehash,
    verify_password, verify_password_or_dummy,
};
pub use role::{Role, RoleSet, UnknownRole};
pub use session::{SessionPolicy, SessionToken, TokenHash};
pub use setup::SetupCode;
