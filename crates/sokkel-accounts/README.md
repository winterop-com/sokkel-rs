# sokkel-accounts

Accounts for HTTP services: who someone is, how they prove it, how long
they stay signed in, and what they may do. Normalized emails, password
rules and argon2id hashing, opaque session tokens stored hashed, a lockout
for repeated wrong passwords, role sets over the application's own role
type, and a first-run claim with a setup code. With the `postgres` feature
it keeps accounts and sessions in its own tables; with the `axum` feature a
handler takes the signed-in account as an extractor, a session can ride on
an `HttpOnly` cookie, and a layer guards against requests another site
causes.

- [Quick start](#quick-start)
- [What it does](#what-it-does)
- [The tables](#the-tables)
- [Axum](#axum)
- [Cookies and cross-site requests](#cookies-and-cross-site-requests)
- [Security notes](#security-notes)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Not included](#not-included)

The API documentation (`cargo doc -p sokkel-accounts --open`) is the full
guide, with a tested example for every part.

## Quick start

```rust
use sokkel_accounts::postgres::{Accounts, Error, MIGRATOR};
use sokkel_accounts::{Role, RoleSet};

/// What an account may do: the application's own roles.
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

    // An admin may do what a member may.
    fn implies(self, other: Access) -> bool {
        self == other || self == Access::Admin
    }
}

async fn start(pool: sqlx::PgPool) -> Result<(), Error> {
    MIGRATOR.run(&pool).await.map_err(sqlx::Error::from)?;
    let accounts = Accounts::<Access>::new(pool);

    let new = accounts
        .sign_up("ada@example.org", "correct horse battery", RoleSet::new([Access::Member]), "Laptop")
        .await?;
    // Send new.token.as_str() to the client, once. Each request after:
    let caller = accounts.authenticate(new.token.as_str()).await?;
    assert!(caller.is_some_and(|c| c.may(Access::Member)));

    accounts.sign_in("ada@example.org", "correct horse battery", "Phone").await?;
    accounts.sign_out(new.token.as_str()).await?;
    Ok(())
}
```

## What it does

- **Emails** are trimmed and checked for shape, kept as typed and compared
  in lower case: `Ada@Example.org` and `ada@example.org` are one account.
- **Passwords** keep `PasswordRules` (10 characters or more, 1024 bytes or
  fewer by default; nothing about kinds of characters) and are hashed with
  argon2id under a `HashingPolicy`: 64 MiB of memory, 3 passes and 1 lane
  by default, each configurable (`HashingPolicy::new(memory_kib, passes,
  lanes)`, `Accounts::with_hashing_policy`). Hashes are PHC strings, which
  record their parameters, so hashes made under other policies keep
  verifying. `needs_rehash` says when one is weaker than the policy (less
  memory or fewer passes; a stronger one is kept), and signing in stores
  a new hash then, so a stronger policy reaches each account at its next
  sign-in. A hash or a verification takes about 100 ms and 64 MiB by
  default; the Postgres flows run them off the async threads, at most
  `with_max_concurrent` at once (the machine's threads, at most 4, by
  default).
- **Sessions** are random 256-bit tokens; only their SHA-256 is stored. A
  `SessionPolicy` ends one after an idle time (30 days by default), each
  use renewing it, and optionally at a maximum age. Signing out deletes it
  at once; signing out everywhere deletes all of an account's.
- **The lockout** counts wrong passwords per normalized email: 5 within 15
  minutes (both parameters) lock that email until the oldest of them is
  15 minutes old, whatever the password. A success clears the count.
- **Roles** are the application's: a type implementing `Role` (stable
  names, which roles imply which). A `RoleSet` holds an account's, with
  `grant`, `revoke` and `allows`; what each role may do stays in the
  application's checks.
- **The first-run claim**: a `SetupCode` made at start-up and printed in
  the log lets whoever reads it make the first administrator, once. Wrong
  codes are locked out like wrong passwords.

## The tables

`postgres::MIGRATOR` makes three tables and records what it ran in
`_sokkel_accounts_migrations`, apart from the application's own history:

| Table | Holds |
|---|---|
| `sokkel_accounts` | id (UUID v7), the email as typed and its unique normalized key, the password's hash, role names, when it was made |
| `sokkel_account_sessions` | the token's SHA-256, the account, the device's label, when it opened and was last used |
| `sokkel_accounts_claim` | one row once the installation is claimed |

The application keeps the rest of what it knows about an account in its
own tables, referencing `sokkel_accounts (id)`; `sign_up_in` writes the
account in the application's transaction.

## Axum

```rust
use axum::{Router, routing::get};
use sokkel_accounts::axum::SignedIn;
use sokkel_accounts::postgres::{Accounts, Caller};
use sokkel_problems::Problem;

async fn admin_only(signed_in: SignedIn<Caller<Access>>) -> Result<&'static str, Problem> {
    signed_in.account.require(Access::Admin)?; // 403 forbidden otherwise
    Ok("welcome")
}

fn router(accounts: Accounts<Access>) -> Router {
    Router::new().route("/admin", get(admin_only)).with_state(accounts)
}
```

`SignedIn` reads `Authorization: Bearer <token>`, or the session cookie
the state names (`Authenticator::session_cookie`), and asks the state's `Authenticator` (which `Accounts` is; a state
with more in it implements it by handing the token on). Without a live
session the answer is `401 unauthorized` as an RFC 9457 problem. The
flows' errors convert to problems with stable codes: `bad_email`,
`weak_password`, `email_taken`, `bad_credentials`, `locked_out`,
`bad_setup_code`, `too_many_tries`, `claimed`.

## Cookies and cross-site requests

A session can ride on an `HttpOnly` cookie, which no script on the page
can read (`@winterop-com/sokkel-api`'s `cookieSession`). A browser sends
that cookie with every request to the server, whatever page caused it, so
**a server that accepts a session cookie must add the guard**:

```rust
use axum::Router;
use sokkel_accounts::axum::{CrossSiteGuard, SameSite, SessionCookie};

let cookie = SessionCookie::new("session") // session_<client>, per client
    .path("/api")
    .same_site(SameSite::Strict);
// The state's Authenticator returns it from `session_cookie`.

let api = Router::new()
    // .route(...)
    .with_state(state)
    .layer(CrossSiteGuard::new()); // after any CORS layer
```

- **`SessionCookie`** picks a request's cookie and makes its headers. By
  default a cookie counts only on a request that names its client in a
  header (`X-Client: web`, the header's name configurable), and that name
  picks the cookie (`session_web`), so each app in one browser keeps its
  own session. `hand_over` puts a new session in the cookie for a request
  that names its client, and leaves the token in the answer for one that
  does not (a script); `clear` ends the cookie on signing out; a bearer
  token, when sent, comes first. The cookie is `HttpOnly`, `SameSite=Lax`
  (or `Strict`), `Path=/` (or the API's path), `Secure` when the request
  came over HTTPS (or always, or never), kept 400 days. `handshake_token`
  takes it on a WebSocket handshake only when `Origin` names `Host`.
  `without_client_header` makes it one cookie for every request, guarded
  by the layer alone.
- **`CrossSiteGuard`** refuses (`403 cross_site`) a request another site
  caused (`Sec-Fetch-Site` other than `same-origin` or `none`, or else an
  `Origin` that is not the host) that may change something and carries no
  bearer token, signing in included; another site's CORS preflights and
  any answer granting it credentials; and a WebSocket handshake whose
  `Origin` is not its `Host`. Bearer tokens are not guarded, as no browser
  sends one by itself. Each part is a setting, and three more are off by
  default: `strict` (every request from another site, reads and bearer
  tokens included: for a local proxy that adds a token of its own), which
  still lets a link from another site open a page (a top-level navigation
  by `GET` or `HEAD`: `Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest:
  document`), as that site cannot read the answer;
  `allowed_hosts` (`421 unknown_host` for any other `Host`, against DNS
  rebinding on loopback and private networks; a name without a port
  allows any port; an empty list serves any host), or `only_hosts`, the
  same but serving no host for an empty list, for settings that must fail
  closed; and `same_origin_resources`
  (`Cross-Origin-Resource-Policy: same-origin` on every answer).
- To be strict about the API alone, layer a strict guard on the API's
  router and a plain one around everything:
  `api.layer(guard.clone().strict(true))`, then
  `Router::new().nest("/api", api).layer(guard)`.
- `from_another_site`, `same_origin` and `host_allowed` are the checks on
  their own.

Both guards hold only while the API grants no other site CORS consent.
**Never put a permissive CORS layer (any origin, or credentials) in front
of routes that read the cookie.** A proxy in front, a development server's
included, must pass `Host` on as the browser sent it, or WebSocket
handshakes are refused.

## Security notes

- Passwords: argon2id (by default 64 MiB, 3 passes, 1 lane, above OWASP's
  minimum), a random salt per hash, only the hash stored, constant-time
  comparison of the result. An email without an account is refused after
  the same argon2 work as a wrong password under the policy, so timing
  does not tell which emails have accounts; an account whose hash was made
  under an earlier policy answers in that policy's time until its next
  sign-in hashes it again.
- Hashing's memory is bounded: at most `max_concurrent` hashes run at once
  in the Postgres flows (by default 4 at most, so 256 MiB), the rest
  waiting their turn.
- Session tokens: 256 bits from the operating system's randomness through
  a cryptographic generator; only the SHA-256 stored, looked up by it, so
  no secret is compared byte by byte and a copy of the database holds no
  working token.
- Setup codes: 60 bits, compared in constant time, guarded by the lockout.
- Nothing is logged by this crate. `Password`, `SessionToken` and
  `SetupCode` print as `hidden` and have no `Display`. Never log a
  request's `Authorization` or `Cookie` header or a sign-in's body.
- Lockout counts are per process and lost on a restart.
- Cookies: set by `SessionCookie` and guarded by `CrossSiteGuard`, as
  above. Keep requests that change things off `GET`.

## Examples

- `cargo run --example rules`: the rules alone, no database.
- `cargo run --example sign_in`: an axum server with claiming, sign-up,
  sign-in, sign-out, a route for signed-in accounts, an admin-only route
  and the lockout (with `Retry-After`). Needs `DATABASE_URL`;
  `-- check` runs every route once in-process and exits.

## Features and dependencies

| Feature | Default | Adds |
|---|---|---|
| `postgres` | yes | the tables, migrations and flows (sqlx, tokio, uuid) |
| `axum` | yes | the extractor, the session cookie, the cross-site guard and problems for the errors (axum, sokkel-problems, tower) |

The core needs argon2 (hashing), sha2 (token hashes), rand (salts, tokens,
codes), subtle (constant-time comparison), chrono (session times), serde
and thiserror. Without features it does no I/O.

## Not included

Changing or resetting a password and verifying an email (they need mail
and a token flow of their own), disabling an account, listing an
account's sessions, multi-factor sign-in and passkeys, and a lockout
shared between processes.
