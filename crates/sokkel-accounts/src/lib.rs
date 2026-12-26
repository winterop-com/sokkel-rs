//! Accounts for HTTP services: who someone is, how they prove it, how long
//! they stay signed in, and what they may do.
//!
//! The rules are in the crate's core, with no I/O: email addresses
//! checked and normalized, password rules and argon2id hashing, opaque
//! session tokens of which only a hash is stored, how long a session
//! lasts, a lockout for repeated wrong passwords, role sets over the
//! application's own role type, and the setup code of a first-run claim.
//! With the `postgres` feature the crate keeps accounts and sessions in
//! its own tables and runs the flows on them; with the `axum` feature a
//! handler takes the signed-in account as an extractor; with the
//! `access-tokens` feature one service issues short-lived signed access
//! tokens that other services check without storage.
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
//! `cargo run --example rules` (no database), `cargo run --example
//! sign_in` (an axum server with sign-up, sign-in, a protected route and
//! the lockout, with `DATABASE_URL` pointing at a database it may create
//! tables in), and, with `--features access-tokens`, `access_tokens` (a
//! central and a regional service exchanging and taking access tokens,
//! and a key rotated) and `access_keys` (a new signing key, or the public
//! key of the one in use).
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
//! and a domain with a dot, at most 254 bytes. Whether mail reaches it is
//! for mail to find out. The address is kept as typed, to show back to its
//! owner, beside its [normalized](Email::normalized) form (lower case),
//! which equality uses and storage keeps unique: `Ada@Example.org` and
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
//! A new password keeps the [`PasswordRules`]: at least so many characters
//! (10 by default) and at most so many bytes (1024), and nothing about
//! kinds of characters, as NIST SP 800-63B advises. The rules make a
//! [`Password`], whose `Debug` hides it.
//!
//! A [`HashingPolicy`] hashes it with argon2id and a random salt, as a PHC
//! string that records its own parameters: 64 MiB of memory, 3 passes and
//! 1 lane by default ([`hash_password`] uses the default).
//! [`verify_password`] checks a candidate against such a string with the
//! parameters it records, so hashes made under other policies keep
//! verifying, and [`HashingPolicy::needs_rehash`] says when one is weaker
//! than the policy (less memory or fewer passes), so worth hashing again
//! after it verifies. A stronger one is kept.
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
//! Hashing and verifying take about 100 ms each and fill the policy's
//! memory, on purpose. An async server runs them off its request threads
//! (`spawn_blocking`) and only so many at once, as the `postgres` flows
//! do: at most [`max_concurrent`](HashingPolicy::max_concurrent) (the
//! machine's threads, at most 4, by default), the rest waiting their
//! turn.
//!
//! [`postgres::Accounts`] hashes under its
//! [hashing policy](postgres::Accounts::with_hashing_policy), and a
//! sign-in whose stored hash is weaker than it stores a new hash of the
//! password. A stronger policy, the default's included, thus reaches each
//! account at its next sign-in; accounts that do not sign in keep the
//! hash they had, which keeps verifying.
//!
//! # Sessions
//!
//! A session is a random [`SessionToken`] (256 bits, as 64 hexadecimal
//! characters) that the client sends with each request, as `Authorization:
//! Bearer <token>` or in a cookie. The client gets it once; storage keeps
//! only its [`TokenHash`] (SHA-256), and finds the session by it. Signing
//! out deletes the session, at once: there is no signed token to wait out,
//! as there would be with a JWT. (The [access tokens](#access-tokens) of
//! the `access-tokens` feature are such signed tokens, and last minutes
//! for that reason.)
//!
//! A [`SessionPolicy`] says how long a session lasts: it lapses after an
//! idle time unused (30 days by default), each use renewing it (sliding
//! expiry), and optionally at a maximum age however much it is used. To
//! save a write per request, it can record a use only when the last
//! recorded one is older than an interval. A server that looks a session
//! up again by itself, as behind an open connection, does so without
//! renewing it (`check_session`, with the `postgres` feature).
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
//! A [`Lockout`] counts failures per key in memory. Under its
//! [`LockoutPolicy`] (5 within 15 minutes by default), a key with that
//! many failures within the window is locked until the oldest of them is
//! a window old; a success clears it. Signing in keys it by the
//! normalized email, not by the address the request came from, because
//! guessing from many addresses is cheap. The price, paid knowingly: anyone
//! can keep an account's owner out for a while by sending wrong passwords
//! on purpose.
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
//! Where tries can arrive at the same time, call
//! [`attempt`](Lockout::attempt) before the work that checks a try. It
//! checks the key and counts the try in one step, and its [`Attempt`]
//! takes how the try ended. Signing in does this.
//!
//! # Roles
//!
//! The application defines its roles as a type implementing [`Role`]: each
//! with a stable name, and which roles imply which (an administrator that
//! may act as anyone). A [`RoleSet`] holds an account's roles, each once,
//! in order; granting and revoking change it, and
//! [`allows`](RoleSet::allows) is the one question an ability check asks
//! of it. What each role may do stays in the application's own checks.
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
//! A fresh installation has no accounts, so no one can be asked to sign in
//! before the first administrator exists. A [`SetupCode`], made at
//! start-up and printed where only the operator can read it (the log),
//! lets whoever has it claim the installation once: a stranger who
//! reaches the server first cannot. Typed codes are compared without case,
//! spaces or dashes, in constant time; wrong codes count against one
//! lockout key for the whole server.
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
//! The `postgres` feature (on by default) adds [`postgres::Accounts`]:
//! the pool, the policies and the lockouts, and the flows on three tables.
//! [`postgres::MIGRATOR`] makes them and records what it ran in its own
//! history table, `_sokkel_accounts_migrations`, so it runs beside the
//! application's migrations without colliding:
//!
//! - `sokkel_accounts`: id (UUID v7), the email as typed and its unique
//!   normalized key, the password's argon2id hash, the role names, when it
//!   was made.
//! - `sokkel_account_sessions`: the token's SHA-256, the account, the
//!   device's label, when the session opened and was last used.
//! - `sokkel_accounts_claim`: one row once the installation is claimed.
//!
//! An application keeps what else it knows of an account (a name, a
//! profile) in its own tables, referencing `sokkel_accounts (id)`; with
//! [`sign_up_in`](postgres::Accounts::sign_up_in) the account and those
//! rows are written in one transaction.
//!
//! The flows: [`sign_up`](postgres::Accounts::sign_up),
//! [`sign_in`](postgres::Accounts::sign_in) (with the lockout),
//! [`authenticate`](postgres::Accounts::authenticate) (a token to a
//! [`Caller`](postgres::Caller), renewing the session),
//! [`sign_out`](postgres::Accounts::sign_out),
//! [`sign_out_everywhere`](postgres::Accounts::sign_out_everywhere),
//! [`grant`](postgres::Accounts::grant),
//! [`revoke`](postgres::Accounts::revoke) and
//! [`set_roles`](postgres::Accounts::set_roles),
//! [`claim`](postgres::Accounts::claim), and
//! [`sweep_sessions`](postgres::Accounts::sweep_sessions) to delete lapsed
//! sessions now and then. Refusals are [`postgres::Error`]s with stable
//! meanings.
//!
//! # Axum
//!
//! The `axum` feature (on by default) adds [`axum::SignedIn`], an
//! extractor for the signed-in account: it reads a bearer token, or the
//! session cookie the state names, and asks the state's
//! [`Authenticator`](axum::Authenticator), which
//! [`postgres::Accounts`] is. A request without a live session gets `401
//! unauthorized` as an RFC 9457 problem (`sokkel-problems`). Every
//! [`postgres::Error`] converts to a problem with a stable code
//! (`bad_email`, `weak_password`, `email_taken`, `bad_credentials`,
//! `locked_out`, `bad_setup_code`, `too_many_tries`, `claimed`), and
//! [`Caller::require`](postgres::Caller::require) answers `403
//! forbidden` for a role the caller lacks.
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
//! [`Authenticator`](axum::Authenticator) for its state and uses the same
//! extractor.
//!
//! # Cookies and cross-site requests
//!
//! A session can ride on an `HttpOnly` cookie instead of a token the page
//! keeps, so a script injected into the page cannot read it
//! (`@winterop-com/sokkel-api`'s `cookieSession`). But a browser sends a
//! cookie with every request to its server, whatever page caused it: a
//! form on another site that posts to the API carries the session too. **A
//! server that accepts a session cookie must guard against requests from
//! other sites**, and the `axum` feature has the parts:
//!
//! - [`axum::SessionCookie`] says which cookie a request's session is in,
//!   and makes the `Set-Cookie` headers that keep and end it (`HttpOnly`,
//!   `SameSite`, `Path`, `Secure` as set or as the request came, a long
//!   `Max-Age`). By default a cookie counts only on a request that names
//!   its client in a header (`X-Client: web`), and that name picks the
//!   cookie (`session_web`), so each app in one browser keeps its own
//!   session. A page on another site cannot send that header unless the
//!   server consents to its script (CORS), so a request it forges carries
//!   no session. [`hand_over`](axum::SessionCookie::hand_over) puts a new
//!   session in the cookie for a request that names its client and leaves
//!   the token in the answer for one that does not (a script),
//!   [`clear`](axum::SessionCookie::clear) ends the cookie on signing out,
//!   and a bearer token, when one is sent, comes before any cookie.
//! - [`axum::CrossSiteGuard`] is a tower layer. It refuses `403
//!   cross_site` for a request another site caused (`Sec-Fetch-Site`, or
//!   an `Origin` that is not the host) that may change something and
//!   carries no bearer token: it may spend the cookie, or open a session
//!   (signing in). It refuses another site's CORS preflights and any
//!   answer granting it credentials, and a WebSocket handshake whose
//!   `Origin` is not its `Host`. Optionally, it refuses every request
//!   from another site (`strict`) but a link followed to a page (a
//!   top-level navigation by `GET`, whose answer that site cannot read),
//!   any `Host` not on a list (`421`, against DNS rebinding:
//!   `allowed_hosts`, where an empty list serves any host, or
//!   `only_hosts`, where it serves none), and sends
//!   `Cross-Origin-Resource-Policy: same-origin`. To be strict about the
//!   API alone, layer a strict guard on its router.
//! - [`allowed_origins`](axum::CrossSiteGuard::allowed_origins) names
//!   origins on other sites that count as the server's own: its apps'
//!   pages elsewhere, which CORS lets call the API. A request whose
//!   `Origin` is on the list passes every check as one from the server's
//!   own site would, so a page there that is signed out, and has no
//!   bearer token to send, can still post. The match is exact on scheme,
//!   host and port (case ignored, a default port the same as none), and
//!   an entry that is not an origin is refused when the guard is built
//!   ([`BadOrigin`](axum::BadOrigin)). The list is empty by default.
//!   **List only origins you trust like your own pages**: a browser may
//!   send the server's cookies with their requests too, as `SameSite`
//!   allows.
//! - [`SessionCookie::handshake_token`](axum::SessionCookie::handshake_token)
//!   takes the cookie on a WebSocket handshake only when its `Origin`
//!   names its `Host`.
//!
//! The two guards hold each other up: the client header keeps the cookie
//! off any request another site forges, and the guard refuses such a
//! request outright, for a browser that sends fetch metadata, and with a
//! cookie that counts without a header. Both hold only while the API
//! answers no other site's request with CORS consent: **never add a
//! permissive CORS layer** (one that allows any origin, or credentials) in
//! front of routes that read the cookie. The guard refuses the
//! combination it can see: add it after any CORS layer, so a preflight
//! reaches it first.
//!
//! A proxy in front of the server must pass `Host` on as the browser sent
//! it (a development server's proxy too: Vite's `changeOrigin` off), or
//! WebSocket handshakes are refused.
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
//! An application split into one central service (accounts, sign-in,
//! sessions) and several services each with a database of its own needs
//! those services to know who is signed in without asking the central one
//! on each request. The `access-tokens` feature adds [`access`]:
//!
//! - The central service's [`access::Issuer`] holds an Ed25519
//!   [`SigningKey`](access::SigningKey) (from the environment or a secret
//!   store) and a list of the audiences (services) it issues for. It turns
//!   a signed-in session into an [`AccessToken`](access::AccessToken) for
//!   one audience, good for a few minutes: 5 by default, at most 60.
//! - The token is a compact JWS signed with EdDSA: a header naming the key
//!   (`kid`), and claims naming the account (`sub`), its email, display
//!   name, phone number (`phone_number`, if the application gives one) and
//!   roles, the issuer (`iss`), the audience (`aud`), and when it was
//!   issued and expires (`iat`, `nbf`, `exp`).
//! - Each other service's [`access::Verifier`] holds the issuer's public
//!   keys, by key id, and checks a token's signature, issuer, audience and
//!   times with no storage and no call to the central service. It answers
//!   the token's [`Claims`](access::Claims), or a
//!   [`VerifyError`](access::VerifyError) naming the check that failed.
//!
//! With `axum`, [`SignedIn`](axum::SignedIn) takes an access token sent
//! as `Authorization: Bearer <token>` the same way as a session, when the
//! state's [`Authenticator::access_token`](axum::Authenticator::access_token)
//! checks it; the handler gets the account and checks roles as before. A
//! state takes:
//!
//! - **sessions only**: `access_token` left out, as every state written
//!   before it;
//! - **access tokens only**: `authenticate` answers `Ok(None)`, and
//!   `access_token` asks the verifier; a service with no accounts of its
//!   own;
//! - **both**: each does its part, and a bearer token shaped as a JWS
//!   (three parts, two dots, which a session token never is) goes to
//!   `access_token`.
//!
//! On the central service, the [`exchange`](axum::exchange) handler
//! trades the request's session (a bearer session token or the cookie) for
//! a token for the audience the body names, refusing an audience the
//! issuer does not know (`400 unknown_audience`), a request without a
//! session (`401`), and one signed in by an access token, so a token
//! cannot buy a newer one.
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
//! **Signing out** ends the session at once, but a token issued before
//! lives until it expires: nothing recalls it, as no service asks the
//! central one. Keep lifetimes to a few minutes, so a signed-out client,
//! or an account whose roles were taken, loses access within them; a
//! client asks for a new token when it gets `401 token_expired`.
//!
//! **Keys** come from the environment (`ACCESS_TOKEN_SIGNING_KEY` on the
//! central service, `ACCESS_TOKEN_PUBLIC_KEYS` on the others, by
//! convention: [`access::SIGNING_KEY_VAR`], [`access::PUBLIC_KEYS_VAR`])
//! or a secret store, as base64url text, never from a file in a
//! repository. `cargo run -p sokkel-accounts --example access_keys
//! --features access-tokens` makes a key and prints it with its public key
//! and key id. **To rotate** it: add the new public key to every verifier,
//! switch the issuer to the new key, and remove the old public key once
//! the last token it signed has expired (at most an hour later).
//!
//! # Security notes
//!
//! - **Passwords** are hashed with argon2id (by default 64 MiB, three
//!   passes, one lane: above OWASP's minimum of 19 MiB and two) and a
//!   random 16-byte salt per hash. Only the hash is stored. Verification
//!   compares in constant time (the `argon2` crate's). An email with no
//!   account is refused after the same argon2 work as a wrong password
//!   under the [`HashingPolicy`]
//!   ([`verify_or_dummy`](HashingPolicy::verify_or_dummy)), so timing does
//!   not tell which emails have accounts; the refusal itself never says
//!   which part was wrong. An account whose hash was made under another
//!   policy (an earlier default) is refused in that policy's time until
//!   its next sign-in hashes it again, so until then timing can tell such
//!   an account from no account.
//! - **Hashing's memory is bounded**: each hash or verification fills the
//!   policy's memory (64 MiB by default) while it runs, and the `postgres`
//!   flows run at most [`max_concurrent`](HashingPolicy::max_concurrent)
//!   at once (4 at most by default, so 256 MiB), queueing the rest: a
//!   flood of sign-ins waits its turn rather than exhausting memory.
//! - **Session tokens** are 256 bits from the operating system's
//!   randomness through a cryptographic generator. Only their SHA-256 is
//!   stored, so a copy of the database holds no working token. A session
//!   is found by looking up its hash, so no secret is compared byte by
//!   byte; a fast hash is enough because a 256-bit random token cannot be
//!   guessed from it.
//! - **Setup codes** (60 bits) are compared in constant time and are
//!   guarded by the lockout.
//! - **Access tokens** are signed with Ed25519 (`ed25519-dalek`, strict
//!   verification: no malleable signatures, no weak keys); a verifier
//!   accepts `EdDSA` and nothing else, so `none` and `HS256` (keyed with
//!   the public key) are refused before any key is used, and it reads the
//!   claims only once the signature holds. Tokens over 4 KiB are not read.
//!   The signing key prints as `hidden`, is zeroed when dropped, and never
//!   leaves the issuing service; a verifier holds public keys only, so a
//!   regional service that is broken into cannot mint tokens. A token is
//!   good until it expires, whatever happens to the session: see
//!   [access tokens](#access-tokens).
//! - **What is hashed:** passwords (argon2id) and session tokens
//!   (SHA-256). **What is stored in the clear:** emails, role names,
//!   session labels and times.
//! - **What is logged:** nothing by this crate. [`Password`],
//!   [`SessionToken`] and [`SetupCode`] (and, with `access-tokens`, the
//!   signing key and access tokens) print as `hidden` with `Debug` and
//!   have no `Display`, so they do not reach a log by accident. A server
//!   error converted to a problem logs its cause (a database error), which
//!   holds no password or token: queries bind them as parameters, which
//!   sqlx does not put in its errors. Never log a request's
//!   `Authorization` or `Cookie` header, or a sign-in's body.
//! - **Lockout counts are per process**: with several instances, a
//!   guesser spread across them gets that many more tries; they are lost
//!   on a restart.
//! - **Cookies**, if used, are set by [`axum::SessionCookie`] (`HttpOnly`,
//!   `SameSite=Lax` or `Strict`, `Secure` over HTTPS) and guarded by
//!   [`axum::CrossSiteGuard`]: see
//!   [cookies and cross-site requests](#cookies-and-cross-site-requests).
//!   Keep requests that change things off `GET`, which the guard lets
//!   through, and never answer another site's request with CORS consent.
//!
//! # Features
//!
//! | Feature | Default | What it adds |
//! |---|---|---|
//! | `postgres` | yes | [`postgres`]: the tables, their migrations and the flows on them (sqlx, tokio, uuid) |
//! | `axum` | yes | [`axum`]: the [`SignedIn`](axum::SignedIn) extractor, the [`SessionCookie`](axum::SessionCookie), the [`CrossSiteGuard`](axum::CrossSiteGuard) layer, and problems for the flows' errors (axum, sokkel-problems, tower) |
//! | `access-tokens` | no | `access`: the issuer, the verifier and the keys of signed access tokens; with `axum`, access tokens in [`SignedIn`](axum::SignedIn) and the `exchange` handler (ed25519-dalek, base64, serde_json, uuid) |
//!
//! Without any, the crate is the rules alone, with no I/O.
//!
//! # Not included
//!
//! - **Changing or resetting a password**, and **verifying an email**:
//!   they need mail, and a token flow of their own.
//! - **Disabling an account** other than ending its sessions and taking
//!   its roles.
//! - **A list of an account's sessions** to end one by one.
//! - **Multi-factor sign-in**, passkeys and sign-in with other providers.
//! - **A lockout shared between processes** (in the database or a cache).
//! - **Recalling an access token** before it expires (a list of revoked
//!   tokens every service would have to ask), refresh tokens, and a JWKS
//!   endpoint publishing the public keys: they are handed to the services
//!   as settings.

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
