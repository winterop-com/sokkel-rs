# sokkel-accounts

Accounts for HTTP services: who a person is, how they prove it, how long
they stay signed in, and what they may do. The crate has:

- normalized emails
- password rules and argon2id hashing
- opaque session tokens, stored hashed
- a lockout for repeated wrong passwords
- role sets over the application's own role type
- a first-run claim with a setup code

Features add more:

- With `postgres`, the crate keeps accounts and sessions in its own tables.
- With `axum`, a handler takes the signed-in account as an extractor. An
  `HttpOnly` cookie can carry a session, and a layer guards against requests
  that another site causes.
- With `access-tokens`, one service issues short-lived signed access tokens
  that other services check without storage.

Contents:

- [Quick start](#quick-start)
- [What it does](#what-it-does)
- [The tables](#the-tables)
- [Axum](#axum)
- [Cookies and cross-site requests](#cookies-and-cross-site-requests)
- [Access tokens](#access-tokens)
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

- **Emails** are trimmed and checked for shape. They are kept as typed and
  compared in lower case: `Ada@Example.org` and `ada@example.org` are one
  account.
- **Passwords** must obey `PasswordRules`: by default 10 characters or more
  and 1024 bytes or fewer, with no rule about kinds of characters.
  - They are hashed with argon2id under a `HashingPolicy`: 64 MiB of memory,
    3 passes and 1 lane by default. You can configure each value
    (`HashingPolicy::new(memory_kib, passes, lanes)`,
    `Accounts::with_hashing_policy`).
  - Hashes are PHC strings, which record their parameters. Thus hashes made
    under other policies continue to verify.
  - `needs_rehash` says when a hash is weaker than the policy (less memory or
    fewer passes). A stronger one is kept. Sign-in then stores a new hash, so
    a stronger policy reaches each account at its next sign-in.
  - A hash or a verification takes about 100 ms and 64 MiB by default. The
    Postgres flows run them off the async threads, at most
    `with_max_concurrent` at the same time. The default is the machine's
    threads, at most 4.
- **Sessions** are random 256-bit tokens. Only their SHA-256 is stored.
  - A `SessionPolicy` ends a session after an idle time (30 days by default).
    Each use renews the session. The policy can also end a session at a
    maximum age.
  - `check_session` looks up a session and does not renew it. It is for a
    server that asks again by itself, as behind an open connection.
  - Sign-out deletes the session at once. Sign-out everywhere deletes all the
    sessions of an account.
- **Access tokens** (`access-tokens`) are Ed25519-signed tokens (a compact
  JWS). One service issues them from a session, and others verify them with
  its public keys alone. Each token is good for a few minutes.
- **The lockout** counts wrong passwords per normalized email. If there are 5
  within 15 minutes (both are parameters), that email is locked, whatever the
  password. The lock ends when the oldest of them is 15 minutes old. A
  success clears the count. A sign-in counts from its start, so sign-ins that
  run at the same time cannot pass the limit.
- **Roles** are the application's: a type that implements `Role` (stable
  names, and which roles imply which). A `RoleSet` holds the roles of an
  account, with `grant`, `revoke` and `allows`. The application's checks
  decide what each role may do.
- **The first-run claim**: a `SetupCode` is made at start-up and printed in
  the log. The person who reads it can make the first administrator, once.
  Wrong codes are locked out like wrong passwords.

## The tables

`postgres::MIGRATOR` makes three tables. It records what it ran in
`_sokkel_accounts_migrations`, apart from the application's own history:

| Table | Holds |
|---|---|
| `sokkel_accounts` | id (UUID v7), the email as typed and its unique normalized key, the password's hash, role names, when it was made |
| `sokkel_account_sessions` | the token's SHA-256, the account, the device's label, when it opened and was last used |
| `sokkel_accounts_claim` | one row once the installation is claimed |

The application keeps its other data about an account in its own tables,
which refer to `sokkel_accounts (id)`. `sign_up_in` writes the account in the
application's transaction.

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

`SignedIn` reads `Authorization: Bearer <token>`, or the session cookie that
the state names (`Authenticator::session_cookie`). It then asks the
`Authenticator` of the state. `Accounts` is an `Authenticator`. A state with
more in it implements `Authenticator` and passes the token on.

Without a live session, the answer is `401 unauthorized` as an RFC 9457
problem. The errors of the flows convert to problems with stable codes:
`bad_email`, `weak_password`, `email_taken`, `bad_credentials`, `locked_out`,
`bad_setup_code`, `too_many_tries`, `claimed`.

## Cookies and cross-site requests

An `HttpOnly` cookie can carry a session, and no script on the page can read
it (`@winterop-com/sokkel-api`'s `cookieSession`). A browser sends that cookie
with every request to the server, whatever page caused it. Thus **a server
that accepts a session cookie must add the guard**:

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

### `SessionCookie`

`SessionCookie` picks the cookie of a request and makes its headers.

- By default, a cookie counts only on a request that names its client in a
  header (`X-Client: web`; you can configure the name of the header). That
  name picks the cookie (`session_web`), so each app in one browser keeps its
  own session.
- `hand_over` puts a new session in the cookie for a request that names its
  client. For a request that does not (a script), it leaves the token in the
  answer.
- `clear` ends the cookie on sign-out.
- A bearer token, when sent, comes first.
- The cookie is `HttpOnly`, `SameSite=Lax` (or `Strict`) and `Path=/` (or the
  path of the API). It is `Secure` when the request came over HTTPS (or
  always, or never). It is kept for 400 days.
- `handshake_token` takes the cookie on a WebSocket handshake only when
  `Origin` names `Host`.
- `without_client_header` makes it one cookie for every request, guarded by
  the layer alone.

### `CrossSiteGuard`

`CrossSiteGuard` refuses (`403 cross_site`):

- a request that another site caused, if it may change something and carries
  no bearer token. This includes sign-in. Another site caused a request if
  `Sec-Fetch-Site` is other than `same-origin` or `none`, or else if `Origin`
  is not the host.
- CORS preflights of another site, and any answer that grants it credentials.
- a WebSocket handshake whose `Origin` is not its `Host`.

Bearer tokens are not guarded, because no browser sends one by itself. Each
part is a setting. These additional settings are off by default:

- `strict` refuses every request from another site, reads and bearer tokens
  included. It is for a local proxy that adds a token of its own. It still
  lets a link from another site open a page, because that site cannot read
  the answer. Such a link is a top-level navigation by `GET` or `HEAD`:
  `Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest: document`.
- `allowed_hosts` answers `421 unknown_host` for any other `Host`, against DNS
  rebinding on loopback and private networks. A name without a port allows
  any port. An empty list serves any host.
- `only_hosts` is the same, but it serves no host for an empty list. Use it
  for settings that must fail closed.
- `same_origin_resources` puts `Cross-Origin-Resource-Policy: same-origin` on
  every answer.

### `allowed_origins`

`allowed_origins` names origins on other sites whose requests count as the
server's own. These are pages of the server's own apps on other origins. CORS
lets them call the API, usually with a bearer token. A page there that is
signed out has no token to send, and the guard would refuse its `POST` as a
request from another site. When its origin is listed, it passes every check as
a request from the server's own site does, WebSocket handshakes included:

  ```rust
  let guard = CrossSiteGuard::new()
      .allowed_origins(["https://app.example.com", "http://localhost:5173"])?;
  ```

- The match is exact on scheme, host and port, and ignores case. A default
  port (80, 443) is the same as no port. Thus `https://app.example.com` does
  not permit `http://`, another port or `www.app.example.com`.
- An entry that is not an origin (a path, a wildcard, another scheme) is a
  `BadOrigin` that names it.
- The guard reads only `Origin`, not `Referer`, and the host list still
  applies.
- An empty list, the default, counts none.
- **List only origins that you trust like your own pages.** A browser may also
  send the server's cookies with their requests, as `SameSite` permits.

### Other checks

To be strict about the API alone, layer a strict guard on the router of the API
and a plain guard around everything: `api.layer(guard.clone().strict(true))`,
then `Router::new().nest("/api", api).layer(guard)`.

`from_another_site`, `same_origin` and `host_allowed` are the checks on their
own.

### CORS and proxies

The client header of `SessionCookie` and the `CrossSiteGuard` layer protect
the cookie only while the API grants no other site CORS consent.
**Never put a permissive CORS layer (any origin, or credentials) in front
of routes that read the cookie.** A proxy in front must pass `Host` on as the
browser sent it, or WebSocket handshakes are refused. This includes the proxy
of a development server.

## Access tokens

Access tokens are for an application that has one central service (accounts,
sign-in, sessions) and several services with databases of their own. These
services must know who is signed in, but not ask the central service on each
request. The `access-tokens` feature (off by default) adds the `access`
module:

```toml
# The central service
sokkel-accounts = { git = "https://github.com/winterop-com/sokkel-rs", tag = "v0.11.0", features = ["access-tokens"] }
# A service that only checks tokens: no Postgres from this crate
sokkel-accounts = { git = "https://github.com/winterop-com/sokkel-rs", tag = "v0.11.0", default-features = false, features = ["axum", "access-tokens"] }
```

- **The token** is a compact JWS signed with EdDSA (Ed25519).
  - The header is `{"alg":"EdDSA","typ":"at+jwt","kid":"<key id>"}`. The key id
    is the RFC 7638 thumbprint of the key.
  - The claims are `iss`, `sub` (the account id), `aud`, `iat`, `nbf`, `exp`
    and `email`. The claims `name`, `phone_number` and `roles` (role names)
    are there if the subject has any.
  - `phone_number` is the OpenID Connect claim, from `Subject::with_phone`,
    and is read as `Claims::phone`.
- **`Issuer`** (central) has an Ed25519 `SigningKey`, the name of the issuer,
  and the audiences that it issues for. `issue(&subject, audience, minutes)`
  refuses any other audience. A token lasts 1 to 60 minutes
  (`Issuer::MAX_MINUTES`). The exchange gives 5 (`Issuer::DEFAULT_MINUTES`)
  unless the request asks for another value.
- **`Verifier`** (every other service) has the public keys of the issuer by
  key id, the expected issuer and its own audience. It also has a leeway for
  clocks (30 seconds by default). `verify::<Role>(token)` checks:
  - the length (at most 4 KiB) and the form
  - that the algorithm is EdDSA (`none`, `HS256` and the rest are refused)
  - the signature, with the key that `kid` names
  - the issuer, the audience, expiry and not-before

  It answers the `Claims`, or a `VerifyError` that names the check that failed.
  It leaves out role names that the role type of the service does not know.
- **Axum:** `SignedIn` takes an access token sent as `Authorization: Bearer`
  the same way as a session. The state must implement
  `Authenticator::access_token` (`Some(self.verifier.verify(token))`). There
  is no database on that path.
  - A state takes sessions only (as before), tokens only (`authenticate`
    answers `Ok(None)`), or both. With both, a bearer token shaped as a JWS
    goes to the verifier.
  - `Claims::require(role)` answers `403` as `Caller::require` does. An expired
    token is `401 token_expired`, and any other refusal is `401 unauthorized`.
- **Exchange:** on the central service, `post(exchange::<State>)` trades the
  session of the request (bearer session token or cookie) for a token.
  - The body is `{"audience": "orders-eu", "minutes": 5}` (`minutes` is
    optional). The answer is
    `{"access_token", "token_type": "Bearer", "expires_in"}`.
  - The state implements `Exchange`: the issuer, and the `Subject` for a
    signed-in account (its id, email, name, phone number and roles).
  - An unknown audience is `400 unknown_audience`, and no session is `401`. A
    request signed in by an access token is also `401`: a token cannot buy a
    newer one.

**Signing out** ends the session at once, but a token that is already issued
is good until it expires. Keep lifetimes to a few minutes. Make clients ask
for a new token on `401 token_expired`.

**Keys** come from the environment or a secret store as base64url text, never
from a file in a repository:

- On the central service, use `SigningKey::from_env(SIGNING_KEY_VAR)`
  (`ACCESS_TOKEN_SIGNING_KEY`).
- On the others, use `PublicKey::list_from_env(PUBLIC_KEYS_VAR)`
  (`ACCESS_TOKEN_PUBLIC_KEYS`, comma separated).
- For text that a settings loader read, use `from_base64`.

`cargo run -p sokkel-accounts --example access_keys --features access-tokens`
makes a key and prints it with its public key and key id. If
`ACCESS_TOKEN_SIGNING_KEY` is set, it prints only the public key and id.

**Rotating the key:**

1. Add the new public key to every verifier, beside the old one.
2. Switch the issuer to the new signing key.
3. Wait until the last token signed with the old key has expired (at most an
   hour).
4. Remove the old public key.

## Security notes

- **Passwords** use argon2id (by default 64 MiB, 3 passes, 1 lane, above
  OWASP's minimum), with a random salt per hash. Only the hash is stored, and
  the result is compared in constant time.
- **Timing of sign-in:** an email without an account is refused after the same
  argon2 work as a wrong password under the policy. Thus timing does not tell
  which emails have accounts. There is one exception: an account whose hash
  was made under an earlier policy. It answers in the time of that policy
  until its next sign-in hashes the password again.
- **Hashing's memory** is bounded: at most `max_concurrent` hashes run at the
  same time in the Postgres flows. The default is 4 at most, so 256 MiB. The
  rest wait their turn.
- **Session tokens** are 256 bits from the operating system's randomness
  through a cryptographic generator. Only the SHA-256 is stored, and sessions
  are looked up by it. Thus no secret is compared byte by byte, and a copy of
  the database holds no working token.
- **Setup codes** are 60 bits, compared in constant time, and guarded by the
  lockout.
- **Access tokens** use Ed25519 with strict verification (no malleable
  signatures, no weak keys). Only `EdDSA` is accepted. The claims are read only
  after the signature holds, and tokens over 4 KiB are not read. The signing
  key stays on the issuing service (zeroed when dropped, `hidden` in `Debug`).
  Verifiers hold public keys only.
- **Logs:** this crate logs nothing. `Password`, `SessionToken` and
  `SetupCode` print as `hidden` and have no `Display`. Never log the
  `Authorization` or `Cookie` header of a request, or the body of a sign-in.
- **Lockout counts** are per process and are lost on a restart.
- **Cookies** are set by `SessionCookie` and guarded by `CrossSiteGuard`, as
  above. Do not use `GET` for requests that change things.

## Examples

- `cargo run --example rules`: the rules alone, no database.
- `cargo run --example sign_in`: an axum server. It has the claim, sign-up,
  sign-in, sign-out, a route for signed-in accounts, an admin-only route and
  the lockout (with `Retry-After`). It needs `DATABASE_URL`. With `-- check`,
  it runs every route once in-process and exits.
- `cargo run --example access_tokens --features access-tokens`: a central and
  a regional service in one process, with no database. It exchanges a session
  for an access token, which the regional service takes without storage. It
  also shows the refusal of an unknown audience, and rotates the key.
- `cargo run --example access_keys --features access-tokens`: a new signing
  key with its public key and key id. If `ACCESS_TOKEN_SIGNING_KEY` has a key,
  it gives the public key and id of that key.

## Features and dependencies

| Feature | Default | Adds |
|---|---|---|
| `postgres` | yes | the tables, migrations and flows (sqlx, tokio, uuid) |
| `axum` | yes | the extractor, the session cookie, the cross-site guard and problems for the errors (axum, sokkel-problems, tower) |
| `access-tokens` | no | the access tokens' issuer, verifier and keys. With `axum`, also tokens in the extractor and the exchange handler (ed25519-dalek, base64, serde_json, uuid) |

The core needs argon2 (hashing), sha2 (token hashes) and rand (salts, tokens,
codes). It also needs subtle (constant-time comparison), chrono (session
times), serde and thiserror. Without features it does no I/O.

## Not included

- a change or reset of a password, and the verification of an email (they
  need mail and a token flow of their own)
- a way to disable an account
- a list of the sessions of an account
- multi-factor sign-in and passkeys
- a lockout shared between processes
- for access tokens: a way to recall one before it expires, refresh tokens and
  a JWKS endpoint (the public keys are settings)
