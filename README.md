# sokkel-rs

The Rust half of sokkel, a foundation for building products: libraries for HTTP services that
every product needs and none should write again, the TypeScript client of their API, and a
template that starts a new product on them. The front half is
[sokkel-ui](https://github.com/winterop-com/sokkel-ui).

## The crates

| Crate | What it does |
|---|---|
| [`sokkel-settings`](crates/sokkel-settings) | Typed settings from defaults, TOML or YAML files, `.env` files, a secrets directory and the environment, each value with where it came from |
| [`sokkel-problems`](crates/sokkel-problems) | HTTP API errors as RFC 9457 problem details: a status, a stable code to branch on, a message, field errors; axum responses and an OpenAPI schema |
| [`sokkel-money`](crates/sokkel-money) | Money as integer minor units of an ISO 4217 currency: arithmetic that refuses mixed currencies, splits that add up, basis points, decimals |
| [`sokkel-ledger`](crates/sokkel-ledger) | Double-entry books on sokkel-money: accounts the program names, entries that cannot be built unbalanced, balances, statements and reversals, with Postgres storage |
| [`sokkel-accounts`](crates/sokkel-accounts) | Accounts: normalized emails, password rules and argon2id hashing, opaque sessions stored hashed, sign-in lockout, app-defined roles, a first-run claim and short-lived signed access tokens for other services, with Postgres storage and an axum extractor |
| [`sokkel-telemetry`](crates/sokkel-telemetry) | Logs, traces and metrics set up once: a log on stderr, and OpenTelemetry over OTLP when an endpoint is set, with an axum layer |
| [`sokkel-live`](crates/sokkel-live) | Live updates for web clients: topics, a hub that fans messages out through bounded buffers, a relay between servers (Postgres `LISTEN`/`NOTIFY`), a JSON envelope, and an axum WebSocket handler with heartbeats and close codes |
| [`sokkel-roads`](crates/sokkel-roads) | Street graphs from OpenStreetMap: shortest and fastest routes by A*, snapping to streets, street names, a compact file format, and an Overpass fetcher |
| [`sokkel-jobs`](crates/sokkel-jobs) | A durable background job queue on Postgres: typed jobs, workers, retries and schedules, enqueued in the caller's own transaction |
| [`sokkel-webapps`](crates/sokkel-webapps) | Web apps built into the binary, served beside the API: client routes to `index.html`, missing files `404`, hashed assets cached for good, apps under paths or on hosts of their own, and a Content-Security-Policy on every page that lets in its inline scripts by hash |
| [`sokkel-plugins`](crates/sokkel-plugins) | Plugins for an app, as programs in any language: a static `plugin.json`, one answer per run or a session of JSON lines over standard input and output, limits on time and size, and calls between plugins that pass through the app |

Each crate's README and crate documentation is its guide, with runnable examples
(`cargo run -p sokkel-settings --example basic`). Integrations (axum, utoipa, Postgres) are
features; a crate's core needs none of them.

`web/packages/sokkel-api` is `@winterop-com/sokkel-api`, the client half for apps on sokkel-ui:
an openapi-fetch client over the app's generated paths, problem+json errors, the session, the
live feed, the language choice and word catalogs, money in minor units; React hooks in `/react`.

## Using them

The crates are not on crates.io. Depend on them from this repository at a tag:

```toml
[dependencies]
sokkel-problems = { git = "https://github.com/winterop-com/sokkel-rs", tag = "v0.9.0", features = ["utoipa"] }
sokkel-settings = { git = "https://github.com/winterop-com/sokkel-rs", tag = "v0.9.0" }
```

To try a change to the crates in a product before it is tagged, point Cargo at a checkout:

```toml
[patch."https://github.com/winterop-com/sokkel-rs"]
sokkel-problems = { path = "../sokkel-rs/crates/sokkel-problems" }
```

`@winterop-com/sokkel-api` is published to GitHub Packages, as sokkel-ui is:
`"@winterop-com/sokkel-api": "0.9.0"`, with the `@winterop-com` scope pointed at
`https://npm.pkg.github.com`.

## Upgrading to 0.9.0

A new crate, [`sokkel-plugins`](crates/sokkel-plugins): plugins for an app, as programs in any
language. Nothing to change in an app, and no migrations; the other crates, the template and
`@winterop-com/sokkel-api` are as they were.

## Upgrading to 0.8.1

A server can look a session up without renewing it, and the template's live feed closes after a
sign-out. Nothing to change in an app, and no migrations; `@winterop-com/sokkel-api` is as it was.

- **The template's live feed closes after a sign-out.** It turns on `sokkel-live`'s recheck: an open
  feed's session is looked up again every 30 seconds, and a feed whose session has ended gets
  `unauthorized` and closes (1008). Only new projects get it; one made earlier copies `recheck`
  and `recheck_every` from the template's `http/live.rs`.
- **`sokkel-accounts`' `Accounts::check_session`** says who holds a session token as `authenticate`
  does, without counting as a use of the session. The template's recheck asks it, so an open feed
  does not keep an idle session alive. A `recheck` that calls `authenticate` renews the session at
  every look: call `check_session` instead.

## Upgrading to 0.8.0

Open WebSocket connections can ask again who is connected, and access tokens can carry a phone
number. Both are off until an app asks for them. One thing to change: code that builds
`sokkel-accounts`' `Subject` or `Claims` field by field adds `phone`. There are no migrations, and
the template and `@winterop-com/sokkel-api` are as they were.

`sokkel-live`'s WebSocket connections can ask again who is connected, and nothing changes for an
app that does not ask for it: rechecks are off by default.

- **`Feed::recheck(&caller)`**, with a default that keeps the caller, is asked every
  `Socket::recheck_every(Some(interval))` while a connection is open, so a feed no longer outlives
  a sign-out or a removed role. `Ok(None)` keeps the caller, `Ok(Some(caller))` replaces it for
  later calls (the topics are not asked again: refuse a caller whose topics should change, and it
  reconnects), and `Err(refusal)` sends the refusal's message and closes with its close, 1008 by
  default as for a refused hello. `serve` then answers the new `Ended::Revoked`.
- **It runs on its timer** whether the client sends anything or not, and **beside the
  connection**: published messages, the client's messages and pings go on while it runs. A
  recheck still running when the next is due is dropped, the caller kept, and the next started;
  a feed that would rather close on a slow check puts its own timeout around it and refuses.
- **`Ended` gained `Revoked`**; it is `#[non_exhaustive]`, so a `match` on it already has a
  catch-all.

`sokkel-accounts`' access tokens can carry a phone number, and nothing changes for an app that
does not give one: a token without it is as before.

- **`Subject::with_phone("+4722000000")`** puts the account's phone number in the token, as the
  OpenID Connect standard claim `phone_number`, and a verifier reads it back as
  `Claims::phone` (`Option<String>`). It is carried as the application gives it, neither checked
  nor rewritten; E.164 is what OpenID Connect recommends. Without it the claim is left out.
- **Tokens issued without it verify as before**, with `Claims::phone` `None`: a service can be
  upgraded before or after the issuer.
- **`Subject` and `Claims` gained a public field.** Code that builds either with a struct
  literal, or takes one apart naming every field, adds `phone`; code that uses `Subject::new` and
  the `with_*` methods changes nothing.

## Upgrading to 0.7.1

A patch to `sokkel-accounts`' cross-site guard, and nothing for an app to change:
`CrossSiteGuard` can count origins on other sites as the server's own, with a list that is empty
by default, so a guard built as before behaves as before. The template and
`@winterop-com/sokkel-api` are as they were.

- **`allowed_origins([...])`** is for a server whose API is called from its own apps' pages on
  other origins, which CORS lets in, with bearer tokens rather than cookies. A signed-out page
  there has no token to send, so its `POST` was refused as from another site (`403 cross_site`).
  A request whose `Origin` is on the list now passes every check as one from the server's own
  site would: writes, CORS preflights, WebSocket handshakes and `strict`. Only `Origin` is read,
  not `Referer`, and `allowed_hosts` still applies.
- **The match is exact** on scheme, host and port, case ignored, with a default port (80 for
  `http`, 443 for `https`) the same as none: `https://app.example.com` lets in neither
  `http://app.example.com`, `https://app.example.com:8443` nor `https://www.app.example.com`.
- **It returns a `Result`**: an entry that is not an origin (a path, a wildcard, another scheme,
  `null`) is refused when the guard is built, as a `BadOrigin` that names it.
- **List only origins you trust like your own pages.** A browser may send the server's cookies
  with their requests too, as `SameSite` allows (a sibling under the same domain gets a `Lax` or
  `Strict` cookie), and a script injected into a listed page could act with them.

## Upgrading to 0.7.0

A new feature, and nothing for an app to change: `sokkel-accounts` can issue and check short-lived
signed access tokens, behind `access-tokens` (off by default), and three examples are renamed. A
state that implements `Authenticator` itself compiles as before. The template and
`@winterop-com/sokkel-api` are as they were.

The access tokens are for an application split into one central service that keeps the accounts
and several services, each with its own database, that need to know who is signed in without
asking it.

- **The token** is a compact JWS signed with EdDSA (Ed25519, `ed25519-dalek`): a `kid` header
  (the key's RFC 7638 thumbprint), and the account (`sub`), its email, display name and roles, the
  issuer, the audience, and when it was issued and expires.
- **`access::Issuer`**, on the central service, signs one from a signed-in session for an
  audience on its list, for 1 to 60 minutes (5 by default in the exchange). Its key comes from
  the environment (`ACCESS_TOKEN_SIGNING_KEY` by convention) or a secret store;
  `cargo run -p sokkel-accounts --example access_keys --features access-tokens` makes one.
- **`access::Verifier`**, on every other service, holds the public keys by key id
  (`ACCESS_TOKEN_PUBLIC_KEYS`, several for rotation) and checks the algorithm (EdDSA only), the
  signature, the issuer, the audience, expiry and not-before, answering the claims or a
  `VerifyError` naming the check that failed. No storage, no call to the central service.
- **Axum:** `SignedIn` takes an access token as `Authorization: Bearer` when the state's
  `Authenticator::access_token` (new, none by default) checks it, so a handler takes the account
  the same way as with a session; a state takes sessions, tokens or both. `SignedIn` has
  `is_access_token`. The `exchange` handler, on the central service, trades a session for a token
  (`400 unknown_audience` for an audience the issuer does not know, `401` without a session).
- `AccountId` is now also `sokkel_accounts::AccountId` (still `postgres::AccountId`), as a token
  names the account without the `postgres` feature.

Signing out ends a session at once, but a token lives until it expires: keep lifetimes to a few
minutes. To rotate the key, add the new public key to every verifier, switch the issuer, then
remove the old key. The template is one service and does not use them.

Three examples are renamed, so no two crates build an example of the same name: `sokkel-accounts`'
`server` is now `sign_in`, `sokkel-telemetry`'s is `http_spans` and `sokkel-webapps`' is
`embedded`. Nothing for an app to change.

## Upgrading to 0.6.0

A new crate, and nothing for an app to change: `sokkel-webapps` is new, and the template now
serves its web app from the binary with it. The other crates and
`@winterop-com/sokkel-api` are as they were.

[`sokkel-webapps`](crates/sokkel-webapps) serves web apps built into the binary
beside the API, so one artifact holds the server and the apps that match it:

- **One app or several**, each under a path (`/`, `/admin/`) or walled off on a host of its own,
  which then serves only its apps. A build is compiled in with rust-embed's derive (re-exported,
  so a program needs no dependency of its own) or given in memory.
- **Client routes get `index.html`; a missing file is `404`**: anything under `assets/` and any
  name with an extension (but under the routes an app names), and anything under `/api`, so an old
  chunk or a mistyped API path is never answered with a page.
- **Caching**: hashed files under `assets/` are kept a year (`immutable`), everything else is
  `no-cache`, with an `ETag` and `304`.
- **A Content-Security-Policy on every page**, from a `Policy` builder: the build's scripts and
  each inline script of the page by its SHA-256 (read at start-up, and again for a rebuilt page),
  `connect-src 'self'` plus what the app adds (a map's tiles), `frame-ancestors 'none'`. Pages
  also carry `Referrer-Policy`, `Cross-Origin-Opener-Policy` and `X-Frame-Options`; every file
  `nosniff` and `Cross-Origin-Resource-Policy: same-origin`, as `CrossSiteGuard`'s
  `same_origin_resources` sends. The crate's guide says how it sits with `CrossSiteGuard` and
  `SessionCookie`.

**The template** serves its web app's build at `/` (`src/web.rs`), inside the guard, so
`server.allowed_hosts` covers the page too; `make build` builds the app and a release binary with
it compiled in. Until the app is built the server serves the API alone. A project made from an
older template can take `src/web.rs`, the `app_serving` split in `lib.rs` and `tests/web.rs` from
`templates/sokkel-app`.

## Upgrading to 0.5.1

A patch to `sokkel-accounts`' cross-site guard, and nothing for an app to change: a strict guard
now lets a link from another site open a page, and `only_hosts` is new. An app that worked
around either can drop the workaround. `@winterop-com/sokkel-api` is as it was.

`sokkel-accounts`' `CrossSiteGuard`:

- **`strict(true)` lets a link from another site open a page.** A top-level navigation by `GET` or
  `HEAD` (`Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest: document`) passes, as the site that
  started it cannot read the answer. A frame, a form posted, and a request from a script or an
  `<img>` from another site are still refused, so a strict API answers as before. To be strict
  about the API alone, layer a strict guard on the API's router and a plain one around the rest.
- **`only_hosts` serves no host for an empty list**, where `allowed_hosts` (unchanged) serves any:
  for a host list read from settings that must fail closed, without a made-up host standing in
  for "none".

## Upgrading to 0.5.0

`sokkel-accounts` guards a session kept in a cookie and hashes passwords more strongly. Two things
change for an app: one that uses `cookieSession` must add `CrossSiteGuard`, and stored password
hashes are upgraded at the next sign-in, at a higher cost for each. `@winterop-com/sokkel-api`'s
code is as it was; its README now names the `X-Client` header `SessionCookie` looks for.

`sokkel-accounts` (the `axum` feature) has what a server needs to keep a session in a cookie:

- **An app that uses `cookieSession` must add the guard.** A browser sends the session cookie
  with every request to the server, whatever page caused it, so a form or script on another site
  can spend it. Put `CrossSiteGuard` in front of the routes that read it: it refuses a request
  another site caused (`Sec-Fetch-Site`, or an `Origin` that is not the host) that may change
  something and carries no bearer token, signing in included, and a WebSocket handshake whose
  `Origin` is not its `Host`. Never answer another site with CORS consent.
- **`SessionCookie`** sets and clears the cookie (`HttpOnly`, `SameSite`, `Path`, `Secure`), and
  by default counts it only on a request that names its client in `X-Client`, one cookie per
  client. `Authenticator::session_cookie` gives it to the `SignedIn` extractor; `cookie_name`
  still works as it did.
- **The template** keeps the web app's session in a cookie (`X-Client: app`, `SameSite=Strict`,
  `Path=/api`) behind the guard, with `server.secure_cookies` and `server.allowed_hosts`
  settings. Its dev server's proxy keeps `Host` (`changeOrigin` off), which the live feed's
  check needs. A project made from an older template can take the same changes from
  `templates/sokkel-app`.

The crate's guide, "Cookies and cross-site requests", has the details.

`sokkel-accounts` hashes passwords under a `HashingPolicy`, and the default is stronger:

- **Argon2id with 64 MiB, 3 passes and 1 lane**, where it was the argon2 crate's default of 19
  MiB and 2 passes (OWASP's minimum). `HashingPolicy::new(memory_kib, passes, lanes)` and
  `Accounts::with_hashing_policy` set another; `hash_password`, `needs_rehash` and
  `verify_password_or_dummy` keep working, under the default.
- **Existing hashes are upgraded at the next sign-in.** They keep verifying; a sign-in whose
  stored hash is weaker than the policy (less memory or fewer passes) stores a new one. A
  stronger hash is kept, so lowering the policy takes nothing from stored hashes. Until an
  account signs in, a wrong password for it is refused in the old hash's time, which timing can
  tell from an email with no account.
- **Each hash and each verification costs about 64 MiB and 100 ms** (under 20 ms before), signing
  in included. The Postgres flows run at most `max_concurrent` at once (the machine's threads,
  at most 4: 256 MiB) and queue the rest; `with_max_concurrent` sets it.

## Upgrading to 0.4.0

`@winterop-com/sokkel-api` can hold a session a server keeps in an `HttpOnly` cookie, with no
token in the page (its README, "A session in a cookie"). One thing changes:

- **`Session.token` is optional.** Code that reads `session.token` as a `string` now sees
  `string | undefined`: pass it on as `session?.token ?? null`, or give the client
  `cookieSession` and keep no token. The crates are as they were.
- **A server that sets the session cookie must guard against requests from other sites**: see
  [Upgrading to 0.5.0](#upgrading-to-050) for `sokkel-accounts`' `CrossSiteGuard` and
  `SessionCookie`.

## Upgrading to 0.3.0

The live relay sends a server only what it watches. Two things change:

- **Upgrade every server at once.** A server on an older release never says what it watches,
  so the servers on 0.3.0 send its clients nothing from theirs. Stop them all, upgrade, start
  them; `sokkel_live::postgres::MIGRATOR` adds the two tables the relay now keeps.
- **A relay of your own adds `watch` and `unwatch`.** `Relay` has them without defaults; one
  that wraps `PgRelay` passes them on, and `send_on` too, or the others send it nothing.

## A new product: the template

`templates/sokkel-app` is where a new product starts: a Rust workspace on the crates with a
domain crate and one example resource, a web app on sokkel-ui and `@winterop-com/sokkel-api`, and
the tooling, CI, rules for agents and documents a project needs. Its
[README](templates/sokkel-app/README.md) says what is in it and what to change first.

```sh
scripts/new-project.sh my-app ../my-app      # beside this checkout
```

`make template-check` makes a project in a temporary directory and runs its `make check` against
this repository's Postgres, in a fresh database; `make template-refresh` writes the template's
generated files again.

## Development

```sh
make db       # Postgres on 127.0.0.1:54331, for the crates that keep data
make check    # format, clippy with warnings denied, the docs, every test, the web package's check
```

`make help` lists the rest. [CLAUDE.md](CLAUDE.md) holds the rules the crates keep.

## License

Source available for reference only; see [LICENSE](LICENSE).
