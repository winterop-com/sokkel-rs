# sokkel-rs

The Rust half of sokkel, a foundation for building products. It has three parts:

- libraries for HTTP services, with the functions that every product needs and none should write
  again
- the TypeScript client of their API
- a template that starts a new product on them

The front half is [sokkel-ui](https://github.com/winterop-com/sokkel-ui).

## The crates

| Crate | What it does |
|---|---|
| [`sokkel-settings`](crates/sokkel-settings) | Typed settings from defaults, TOML or YAML files, `.env` files, a secrets directory and the environment. Each value keeps its source |
| [`sokkel-problems`](crates/sokkel-problems) | HTTP API errors as RFC 9457 problem details: a status, a stable code to branch on, a message, field errors. It has axum responses and an OpenAPI schema |
| [`sokkel-money`](crates/sokkel-money) | Money as integer minor units of an ISO 4217 currency: arithmetic that refuses mixed currencies, splits that add up, basis points, decimals |
| [`sokkel-ledger`](crates/sokkel-ledger) | Double-entry books on sokkel-money, with accounts that the program names. It refuses to build an unbalanced entry. It has balances, statements and reversals, with Postgres storage |
| [`sokkel-accounts`](crates/sokkel-accounts) | Accounts: normalized emails, password rules and argon2id hashing, opaque sessions stored hashed, sign-in lockout, app-defined roles and a first-run claim. It also has short-lived signed access tokens for other services, Postgres storage and an axum extractor |
| [`sokkel-telemetry`](crates/sokkel-telemetry) | Logs, traces and metrics, set up once: a log on stderr, and OpenTelemetry over OTLP when an endpoint is set. It has an axum layer |
| [`sokkel-live`](crates/sokkel-live) | Live updates for web clients: topics, a hub that sends messages to all subscribers through bounded buffers, and a JSON envelope. It has a relay between servers (Postgres `LISTEN`/`NOTIFY`), and an axum WebSocket handler with heartbeats and close codes |
| [`sokkel-roads`](crates/sokkel-roads) | Street graphs from OpenStreetMap: shortest and fastest routes by A*, snapping to streets, street names, a compact file format, and an Overpass fetcher |
| [`sokkel-highlight`](crates/sokkel-highlight) | Finds the comments, strings, numbers and words of source code that get a color, in 28 languages and formats, with no dependencies. The program selects the colors |
| [`sokkel-markdown`](crates/sokkel-markdown) | Reads CommonMark, the Markdown additions of GitHub and `$` math into a typed tree, with the place of each node in the text. Its time grows with the length of the text. The program draws the tree |
| [`sokkel-jobs`](crates/sokkel-jobs) | A durable background job queue on Postgres: typed jobs, workers, retries and schedules. The caller can enqueue a job in its own transaction |
| [`sokkel-webapps`](crates/sokkel-webapps) | Web apps built into the binary and served beside the API. Client routes get `index.html`, missing files get `404`, and browsers cache hashed assets permanently. Apps are under paths or on hosts of their own. Every page has a Content-Security-Policy that permits its inline scripts by hash |
| [`sokkel-plugins`](crates/sokkel-plugins) | Plugins for an app, as programs in any language. A plugin has a static `plugin.json`. It gives one answer per run, or holds a session of JSON lines over standard input and output. There are limits on time and size, and calls between plugins go through the app |

The README and the crate documentation of each crate are its guide. They have runnable examples
(`cargo run -p sokkel-settings --example basic`). Integrations (axum, utoipa, Postgres) are
features. The core of a crate needs none of them.

`web/packages/sokkel-api` is `@winterop-com/sokkel-api`, the client half for apps on sokkel-ui. It
has:

- an openapi-fetch client over the generated paths of the app
- problem+json errors, the session and the live feed
- the language choice and word catalogs
- money in minor units
- React hooks in `/react`

## Using them

The crates are not on crates.io. Depend on them from this repository at a tag:

```toml
[dependencies]
sokkel-problems = { git = "https://github.com/winterop-com/sokkel-rs", tag = "v0.12.2", features = ["utoipa"] }
sokkel-settings = { git = "https://github.com/winterop-com/sokkel-rs", tag = "v0.12.2" }
```

To try a change to the crates in a product before the change has a tag, point Cargo at a checkout:

```toml
[patch."https://github.com/winterop-com/sokkel-rs"]
sokkel-problems = { path = "../sokkel-rs/crates/sokkel-problems" }
```

`@winterop-com/sokkel-api` is published to GitHub Packages, as sokkel-ui is. Depend on
`"@winterop-com/sokkel-api": "0.12.2"`, and point the `@winterop-com` scope at
`https://npm.pkg.github.com`.

## Upgrading to 0.12.2

Nothing breaks. `sokkel-roads` has a new function, `RoadGraph::route_avoiding`. It gives the best route that goes around
some places, for example a toll gate or a closed bridge.

## Upgrading to 0.12.1

There are no migrations, and the template does not change. A project that exists needs no change.

- **`sokkel_plugins::MANIFEST_SCHEMA` is a JSON Schema of the common part of a `plugin.json`.** An app adds the
  schema of its own section and gives the result to the authors of its plugins. An editor then shows the keys
  and marks a mistake. `Manifest::parse` does not use it.

## Upgrading to 0.12.0

There are no migrations, and the template does not change. A project that exists needs no change.

- **`sokkel-markdown` is a new crate.** It reads Markdown into a tree, with the place of each node in the
  text. A project that reads Markdown with another parser can change to it. The names of the nodes and of
  their fields are those of mdast.

## Upgrading to 0.11.5

There are no migrations, and the template does not change. A project that exists needs no change, with one
exception: if it makes a `sokkel_plugins::Settings` with every field, end it with `..Settings::default()`.

- **`Plugins::output` gives what a plugin prints, as bytes.** It is for a plugin that prints plain text. `ask`
  still reads JSON.
- **`Settings::shows_errors` sends all errors of a plugin to the standard error of the app.** It is for a
  person who writes a plugin. It is off by default.

## Upgrading to 0.11.4

There are no migrations, and no signature that exists changes. An app can see these changes:

- **`Email::parse` refuses a control character and a space inside an address.** An account that exists with
  such an address can still sign in. To find such an account in your own code, use the new
  `Email::parse_stored`.
- **`Accounts::sign_up` hashes the password before it takes a connection.** Many sign-ups at the same time
  thus do not hold every connection of the pool.
- **Text with U+0000 no longer gives a server error** in the label of a session or in the error of a job.
- **A relay of `sokkel-live` that loses a message tells its subscribers**, as for a lost connection.
- **`sokkel-highlight` reads long text in linear time.**

A project copies the template one time, so a project that exists does not get the changes of the template.
Do these by hand. The diff is `git diff v0.11.3 v0.11.4 -- templates/sokkel-app/project` in a checkout of this
repository.

1. **The live feed** (`http/live.rs`): when `authenticate` gives an error of the database, close the feed with
   1013 and send no `unauthorized`. Before, the web app stopped its feed for good after a short failure of
   the database.
2. **The `grant` command** (`main.rs`): read the address with `Email::parse_stored`.
3. **Text that a person writes** (`note.rs`, `http/error.rs`, `problems.ts`): refuse U+0000 with the code
   `bad_character`. Postgres cannot keep it, and the answer was a server error.

## Upgrading to 0.11.3

There are no migrations, and no change of an API that exists. A project that exists needs no change.
`sokkel-highlight` is a new crate.

## Upgrading to 0.11.2

There are no migrations, and no change of an API that exists. A project that exists needs no change.

- **`scripts/new-project.sh` makes a project that depends on the newest release**: a `tag` for each
  crate, and the same version of `@winterop-com/sokkel-api`. Before, the project read both by path from
  a checkout, so each change there reached it. `SOKKEL_PATH` still gives that. A project that exists
  does not change; `docs/development.md` in a new project tells how to move to a new version.
- **The template's web app is on sokkel-ui 0.46.8.** Before, it was on 0.41.4. The sign-in screen asks for an
  email address with `identifier="email"`, and its first line has the name of the app.

## Upgrading to 0.11.1

There are no migrations, and no change of an API that exists.

- **The template's server listens for the stop signals before it opens its port.** Before, a signal
  in the first moment could end the server without the clean stop, and the test of the stop could
  fail on a busy computer. For an older project, copy `shutdown_signal` and its call from `main.rs`.
- **`sokkel-live`'s `Hub::drained` waits until no subscription is left, and the template's server
  waits for it before it exits.** Before, the server could exit before a live feed had sent its close
  frame. The app then saw a lost connection, not 1001. For an older project, copy the `select!` at
  the end of `main.rs`.
- **`sokkel-plugins` always gives `Error::Cancelled` for a cancelled call, and `Error::TimedOut` for
  a call without an answer in time.** Before, a plugin that waited for another plugin could answer
  first with the error as text, and the app received that as a good answer.

## Upgrading to 0.11.0

An app can see these changes in behavior:

- the limit on the length of a relayed topic
- a session store that follows the other tabs of the browser

There are no migrations.

- **`sokkel-live`'s `PgRelay` announces a topic of at most 2000 bytes as JSON.** The limit was 7900
  bytes, but Postgres refuses a row of the interest table above about 2700 bytes. The relay does not
  announce a longer topic, and its hub does not receive that topic from the other processes. If the
  database can never keep a topic, the relay gives that announcement up. It tries an announcement
  again only after a fault that can go away. Thus one topic cannot hold the announcements after it.
- **`@winterop-com/sokkel-api`'s `connectLive` gives a topic a new count after `unsubscribe` and
  `subscribe`.** The last `seq` of the old subscription does not apply to the new one. Thus the
  feed does not take the first message of the new subscription as a gap.
- **`@winterop-com/sokkel-api`'s `createSessionStore` follows the other tabs of the browser.** A
  store on the default `localStorage` reads the session again when another tab changes it, and
  calls its listeners. Thus a tab does not continue as an account that signed out in another tab. A
  store with a `storage` of its own does not do this.
- **The template's server stops at SIGTERM and at Ctrl-C, and the stop has a time limit.** The
  setting `server.stop_seconds` (25 by default) is the time that the open requests get. After it,
  the server stops and cuts the connections that are still open. The examples and the docs of
  `sokkel-jobs` show a shutdown signal for Ctrl-C and SIGTERM.
- **The template's `signOut` keeps the session when the server does not confirm the sign-out.** It
  throws, and the app shows the failure. A 204 or a 401 ends the session on the page, as before.
  The API package of the template has a test of this, which `bun test` runs.
- **The template's CI pins its actions by commit hash, and its token can only read the contents.**
  Bun comes from npm. Only new projects get the changes of the template. For an older project, copy them
  from the template's `main.rs`, `config.rs`, `web/packages/api`, `web/apps/app/src/App.tsx`,
  `words.ts` and `.github/workflows/ci.yaml`.

## Upgrading to 0.10.0

The sign-in lockout and the live connections have new limits. An app can see two changes in
behavior: the limit on a message from a client, and sign-ins that run at the same time. There are no
migrations. `@winterop-com/sokkel-api` did not change.

- **`sokkel-live`'s `Socket::upgrade` limits a message from a client to 64 KiB.** The same number
  limits each frame. The connection of a larger message ends. `Socket::max_message(bytes)` changes
  the limit. A handler that calls `Socket::serve` does the upgrade itself: set `max_message_size`
  and `max_frame_size` on its `WebSocketUpgrade`.
- **`sokkel-accounts`' `Accounts::sign_in` counts a sign-in from its start.** The check of the
  lockout and the count are one step. Thus sign-ins for one email that run at the same time cannot
  pass the limit, and the sign-ins above the limit get `Error::LockedOut`. A success clears the
  count. A sign-in that a database error stops does not count. `Accounts::claim` counts a wrong
  setup code in the same way.
- **`Lockout::attempt(key)`** checks a key and counts a try in one step. It gives an `Attempt`:
  `failed` keeps the count, `succeeded` clears the key, and a drop without an answer takes the count
  back. Where tries can arrive at the same time, use it in place of `is_locked` and
  `record_failure`.
- **A `Lockout` keeps less.** It keeps the SHA-256 of a key that is longer than an email address
  can be (254 bytes). It drops the keys whose failures have all expired one time in each window.
- **The template serves the API reference (`/api/docs`) only when `server.api_reference` is on.**
  The page loads a script from a public CDN, so it is off by default. `make server` and
  `make demo` turn it on. The account routes of the template refuse a body over 16 KiB. Only new
  projects get these. For an older project, copy them from the template's `config.rs`, `state.rs`,
  `lib.rs` and `http/account.rs`.

## Upgrading to 0.9.0

There is a new crate, [`sokkel-plugins`](crates/sokkel-plugins): plugins for an app, as programs in
any language. An app has nothing to change, and there are no migrations. The other crates, the
template and `@winterop-com/sokkel-api` did not change.

## Upgrading to 0.8.1

A server can look up a session and not renew it, and the live feed of the template closes after a
sign-out. An app has nothing to change, and there are no migrations. `@winterop-com/sokkel-api` did
not change.

- **The template's live feed closes after a sign-out.** The template now uses the recheck of
  `sokkel-live`: the server looks up the session of an open feed again every 30 seconds. If the
  session has ended, the feed gets `unauthorized` and closes (1008). Only new projects get this. For
  an older project, copy `recheck` and `recheck_every` from the template's `http/live.rs`.
- **`sokkel-accounts`' `Accounts::check_session`** tells who holds a session token, as
  `authenticate` does, but it does not count as a use of the session. The recheck of the template
  uses it, so an open feed does not keep an idle session alive. A `recheck` that calls
  `authenticate` renews the session each time: call `check_session` instead.

## Upgrading to 0.8.0

Open WebSocket connections can ask again who is connected, and access tokens can carry a phone
number. Both are off until an app asks for them. There is one thing to change: code that builds
`sokkel-accounts`' `Subject` or `Claims` field by field must add `phone`. There are no migrations.
The template and `@winterop-com/sokkel-api` did not change.

`sokkel-live`'s WebSocket connections can ask again who is connected. Rechecks are off by default,
so nothing changes for an app that does not ask for them.

- **`Feed::recheck(&caller)`** has a default that keeps the caller. While a connection is open, the
  server calls it at every `Socket::recheck_every(Some(interval))`. Thus a feed no longer continues
  after a sign-out or after the removal of a role. The answers are:
  - `Ok(None)` keeps the caller.
  - `Ok(Some(caller))` replaces the caller for later calls. The server does not ask for the topics
    again. If the topics of a caller must change, refuse the caller, and it reconnects.
  - `Err(refusal)` sends the message of the refusal and closes with its close code. The default is
    1008, as for a refused hello. `serve` then answers the new `Ended::Revoked`.
- **It runs on its timer**, whether the client sends anything or not. It runs **beside the
  connection**: published messages, the messages of the client and pings continue during the
  recheck. If a recheck still runs when the next is due, the server drops it, keeps the caller and
  starts the next. If a feed must close on a slow check, put a timeout around the check in the feed,
  and refuse.
- **`Ended` gained `Revoked`.** It is `#[non_exhaustive]`, so a `match` on it already has a
  catch-all.

`sokkel-accounts`' access tokens can carry a phone number. Nothing changes for an app that does not
give one: a token without it is the same as before.

- **`Subject::with_phone("+4722000000")`** puts the phone number of the account in the token, as the
  OpenID Connect standard claim `phone_number`. A verifier reads it back as `Claims::phone`
  (`Option<String>`). The token carries the number as the application gives it: the crate does not
  check it or change it. OpenID Connect recommends E.164. Without a phone number, the token does not
  have the claim.
- **Tokens issued without it verify as before**, with `Claims::phone` `None`. You can upgrade a
  service before or after the issuer.
- **`Subject` and `Claims` gained a public field.** Add `phone` to code that builds one of them with
  a struct literal, or that names every field to take one apart. Code that uses `Subject::new` and
  the `with_*` methods has nothing to change.

## Upgrading to 0.7.1

This is a patch to the cross-site guard of `sokkel-accounts`, and an app has nothing to change.
`CrossSiteGuard` can count origins on other sites as the server's own. The list is empty by default,
so a guard that is built as before operates as before. The template and `@winterop-com/sokkel-api`
did not change.

- **`allowed_origins([...])`** is for a server whose own apps have pages on other origins. CORS lets
  these pages call the API, and they use bearer tokens, not cookies. A signed-out page there has no
  token to send, so the guard refused its `POST` as a request from another site (`403 cross_site`).
  A request whose `Origin` is on the list now passes every check, as a request from the server's own
  site does. This includes writes, CORS preflights, WebSocket handshakes and `strict`. The guard
  reads only `Origin`, not `Referer`, and `allowed_hosts` still applies.
- **The match is exact** on scheme, host and port, and ignores case. A default port (80 for `http`,
  443 for `https`) is the same as no port. `https://app.example.com` does not permit
  `http://app.example.com`, `https://app.example.com:8443` or `https://www.app.example.com`.
- **It returns a `Result`.** An entry that is not an origin is refused when the guard is built, as a
  `BadOrigin` that names it. Examples are a path, a wildcard, another scheme and `null`.
- **List only origins that you trust like your own pages.** A browser may also send the server's
  cookies with their requests, as `SameSite` permits. For example, a sibling under the same domain
  gets a `Lax` or `Strict` cookie. A script that is injected into a listed page could use these
  cookies.

## Upgrading to 0.7.0

There is a new feature, and an app has nothing to change. `sokkel-accounts` can issue and check
short-lived signed access tokens, behind `access-tokens` (off by default). Three examples have new
names. A state that implements `Authenticator` itself compiles as before. The template and
`@winterop-com/sokkel-api` did not change.

The access tokens are for an application that has one central service and several other services.
The central service keeps the accounts. Each other service has its own database, and must know who
is signed in without a request to the central service.

- **The token** is a compact JWS signed with EdDSA (Ed25519, `ed25519-dalek`). It has a `kid` header
  (the RFC 7638 thumbprint of the key). It has the account (`sub`), its email, display name and
  roles, the issuer, the audience, and the times of issue and expiry.
- **`access::Issuer`**, on the central service, signs a token from a signed-in session for an
  audience on its list. The token lasts 1 to 60 minutes (5 by default in the exchange). The key
  comes from the environment (`ACCESS_TOKEN_SIGNING_KEY` by convention) or a secret store.
  `cargo run -p sokkel-accounts --example access_keys --features access-tokens` makes one.
- **`access::Verifier`**, on every other service, holds the public keys by key id
  (`ACCESS_TOKEN_PUBLIC_KEYS`, several for rotation). It checks the algorithm (EdDSA only), the
  signature, the issuer, the audience, expiry and not-before. It answers the claims, or a
  `VerifyError` that names the check that failed. It uses no storage and does not call the central
  service.
- **Axum:** `SignedIn` takes an access token as `Authorization: Bearer`, if the state checks it with
  `Authenticator::access_token` (new, none by default). Thus a handler takes the account the same
  way as with a session. A state takes sessions, tokens or both. `SignedIn` has `is_access_token`.
- **Exchange:** the `exchange` handler, on the central service, trades a session for a token. It
  answers `400 unknown_audience` for an audience that the issuer does not know, and `401` without a
  session.
- `AccountId` is now also `sokkel_accounts::AccountId` (still `postgres::AccountId`), because a
  token names the account without the `postgres` feature.

A sign-out ends a session at once, but a token is good until it expires: keep lifetimes to a few
minutes. To rotate the key:

1. Add the new public key to every verifier.
2. Switch the issuer.
3. Wait until the last token signed with the old key has expired (at most an hour).
4. Remove the old key.

The template is one service and does not use access tokens.

Three examples have new names, so that no two crates build an example of the same name.
`sokkel-accounts`' `server` is now `sign_in`, `sokkel-telemetry`'s is `http_spans` and
`sokkel-webapps`' is `embedded`. An app has nothing to change.

## Upgrading to 0.6.0

There is a new crate, `sokkel-webapps`, and an app has nothing to change. The template now uses it
to serve its web app from the binary. The other crates and `@winterop-com/sokkel-api` did not
change.

[`sokkel-webapps`](crates/sokkel-webapps) serves web apps that are built into the binary beside the
API. Thus one artifact holds the server and the apps that match it:

- **One app or several.** Each app is under a path (`/`, `/admin/`) or isolated on a host of its
  own, which then serves only its apps. Compile a build in with rust-embed's derive (re-exported, so
  a program needs no dependency of its own), or give the build in memory.
- **Client routes get `index.html`; a missing file is `404`.** The `404` is for anything under
  `assets/` and any name with an extension (but not under the routes that an app names). It is also
  for anything under `/api`. Thus an old chunk or an incorrect API path never gets a page as its
  answer.
- **Caching**: hashed files under `assets/` are kept for a year (`immutable`). Everything else is
  `no-cache`, with an `ETag` and `304`.
- **A Content-Security-Policy on every page**, from a `Policy` builder. It permits the scripts of
  the build, and each inline script of the page by its SHA-256. The server reads the inline scripts
  at start-up, and again for a rebuilt page. The policy also has `connect-src 'self'` plus what the
  app adds (a map's tiles), and `frame-ancestors 'none'`.
- **Other headers.** Pages also carry `Referrer-Policy`, `Cross-Origin-Opener-Policy` and
  `X-Frame-Options`. Every file carries `nosniff` and `Cross-Origin-Resource-Policy: same-origin`,
  as `CrossSiteGuard`'s `same_origin_resources` sends. The guide of the crate tells how to use it
  with `CrossSiteGuard` and `SessionCookie`.

**The template** serves the build of its web app at `/` (`src/web.rs`), inside the guard, so
`server.allowed_hosts` covers the page too. `make build` builds the app, and a release binary with
the app compiled in. Until the app is built, the server serves the API alone. For a project made
from an older template, you can take `src/web.rs`, the `app_serving` split in `lib.rs` and
`tests/web.rs` from `templates/sokkel-app`.

## Upgrading to 0.5.1

This is a patch to the cross-site guard of `sokkel-accounts`, and an app has nothing to change. A
strict guard now lets a link from another site open a page, and `only_hosts` is new. If an app has a
workaround for one of these, you can remove the workaround. `@winterop-com/sokkel-api` did not
change.

`sokkel-accounts`' `CrossSiteGuard`:

- **`strict(true)` lets a link from another site open a page.** A top-level navigation by `GET` or
  `HEAD` (`Sec-Fetch-Mode: navigate` and `Sec-Fetch-Dest: document`) passes, because the site that
  started it cannot read the answer. The guard still refuses these from another site: a frame, a
  posted form, and a request from a script or an `<img>`. Thus a strict API answers as before. To be
  strict about the API alone, layer a strict guard on the router of the API and a plain guard around
  the rest.
- **`only_hosts` serves no host for an empty list**, but `allowed_hosts` (unchanged) serves any
  host. Use `only_hosts` for a host list that is read from settings and must fail closed. You do not
  need a false host name to mean "none".

## Upgrading to 0.5.0

`sokkel-accounts` guards a session kept in a cookie and hashes passwords more strongly. Two things
change for an app:

- An app that uses `cookieSession` must add `CrossSiteGuard`.
- Stored password hashes are upgraded at the next sign-in, and each hash costs more.

The code of `@winterop-com/sokkel-api` did not change. Its README now names the `X-Client` header
that `SessionCookie` looks for.

`sokkel-accounts` (the `axum` feature) has what a server needs to keep a session in a cookie:

- **An app that uses `cookieSession` must add the guard.** A browser sends the session cookie with
  every request to the server, whatever page caused it. Thus a form or script on another site can
  use the cookie. Put `CrossSiteGuard` in front of the routes that read it. Never answer another
  site with CORS consent. The guard refuses:
  - a request that another site caused (`Sec-Fetch-Site`, or an `Origin` that is not the host), if
    it may change something and carries no bearer token. This includes sign-in.
  - a WebSocket handshake whose `Origin` is not its `Host`.
- **`SessionCookie`** sets and clears the cookie (`HttpOnly`, `SameSite`, `Path`, `Secure`). By
  default, the cookie counts only on a request that names its client in `X-Client`, with one cookie
  per client. `Authenticator::session_cookie` gives it to the `SignedIn` extractor. `cookie_name`
  still operates as before.
- **The template** keeps the session of the web app in a cookie (`X-Client: app`, `SameSite=Strict`,
  `Path=/api`) behind the guard, with `server.secure_cookies` and `server.allowed_hosts` settings.
  The proxy of its dev server keeps `Host` (`changeOrigin` off), which the check of the live feed
  needs. For a project made from an older template, you can take the same changes from
  `templates/sokkel-app`.

For the details, refer to "Cookies and cross-site requests" in the guide of the crate.

`sokkel-accounts` hashes passwords under a `HashingPolicy`, and the default is stronger:

- **Argon2id with 64 MiB, 3 passes and 1 lane.** Before, it was the default of the argon2 crate: 19
  MiB and 2 passes (OWASP's minimum). `HashingPolicy::new(memory_kib, passes, lanes)` and
  `Accounts::with_hashing_policy` set another. `hash_password`, `needs_rehash` and
  `verify_password_or_dummy` continue to operate, under the default.
- **Existing hashes are upgraded at the next sign-in.** They continue to verify. If the stored hash
  is weaker than the policy (less memory or fewer passes), the sign-in stores a new one. A stronger
  hash is kept, so a lower policy does not weaken stored hashes. Until an account signs in, a wrong
  password for it is refused in the time of the old hash. Timing can tell this from an email with no
  account.
- **Each hash and each verification costs about 64 MiB and 100 ms** (under 20 ms before). This
  includes sign-in. The Postgres flows run at most `max_concurrent` at the same time (the machine's
  threads, at most 4: 256 MiB) and queue the rest. `with_max_concurrent` sets it.

## Upgrading to 0.4.0

`@winterop-com/sokkel-api` can hold a session that a server keeps in an `HttpOnly` cookie, with no
token in the page. Refer to "A session in a cookie" in its README. One thing changes:

- **`Session.token` is optional.** Code that reads `session.token` as a `string` now sees
  `string | undefined`. Pass it on as `session?.token ?? null`, or give the client `cookieSession`
  and keep no token. The crates did not change.
- **A server that sets the session cookie must guard against requests from other sites**: see
  [Upgrading to 0.5.0](#upgrading-to-050) for `sokkel-accounts`' `CrossSiteGuard` and
  `SessionCookie`.

## Upgrading to 0.3.0

The live relay sends a server only what it watches. Two things change:

- **Upgrade every server at once.** A server on an older release never says what it watches. Thus
  the servers on 0.3.0 send its clients nothing from their own. Stop all the servers, upgrade them,
  and start them. `sokkel_live::postgres::MIGRATOR` adds the two tables that the relay now keeps.
- **A relay of your own adds `watch` and `unwatch`.** `Relay` has them without defaults. If your
  relay wraps `PgRelay`, pass them on, and `send_on` too. If you do not, the other servers send it
  nothing.

## A new product: the template

A new product starts from `templates/sokkel-app`. It has:

- a Rust workspace on the crates, with a domain crate and one example resource
- a web app on sokkel-ui and `@winterop-com/sokkel-api`
- the tooling, CI, rules for agents and documents that a project needs

Its [README](templates/sokkel-app/README.md) tells what is in it and what to change first.

```sh
scripts/new-project.sh my-app ../my-app      # beside this checkout
```

`make template-check` makes a project in a temporary directory. It then runs the project's
`make check` against the Postgres of this repository, in a fresh database. `make template-refresh`
writes the generated files of the template again.

## Development

```sh
make db       # Postgres on 127.0.0.1:54331, for the crates that keep data
make check    # format, clippy with warnings denied, the docs, every test, the web package's check
```

`make help` lists the rest. [CLAUDE.md](CLAUDE.md) has the rules that the crates keep.

## License

Source available for reference only; see [LICENSE](LICENSE).
