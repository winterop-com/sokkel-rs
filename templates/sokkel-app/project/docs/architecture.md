# Architecture

What the code is, and where a change goes.

## The pieces

| Piece | What it holds |
|---|---|
| `crates/app-name-domain` | The rules, with no I/O: types that cannot hold a bad value (`Title`, `Text`), the refusals (`NoteError`), the ports storage is reached through (`ports::Notes`), and the use cases (`use_cases::write`, `use_cases::latest`) |
| `crates/app-name-server` | Everything around the rules: the HTTP API (`http/`), Postgres (`store.rs`), accounts (`sokkel-accounts`), settings (`config.rs`), telemetry (`telemetry.rs`), the web app's build served at `/` (`web.rs`) and the binary (`main.rs`) |
| `migrations/` | The database's tables, one file per change, applied at start-up after the accounts' own |
| `web/packages/api` | The OpenAPI document, the types generated from it, and this API's calls, codes, languages and live messages on `@winterop-com/sokkel-api` (the client, problems, the session, the live feed) |
| `web/apps/app` | The web app on sokkel-ui: the sign-in screen, the frame, the pages; built into `dist/`, which the server serves |

## A request's path

A request passes the guard against requests another site causes first (below). A handler in
`crates/app-name-server/src/http/` reads it: its body through the extractors in `extract.rs` (so
a body that does not read is a problem like any other), and for a route that needs a session, the
bearer token or the web app's session cookie, which `sokkel-accounts`' `SignedIn` extractor turns
into the caller. It calls one use case of the domain over the Postgres adapter, and turns the
result into JSON, or a refusal into a problem through the table in `error.rs`.

A request no route answers goes to the web app (`web.rs`): a file of its build, or, for `/`, its
page, with a Content-Security-Policy that lets it run only the build's scripts and talk only to
this host. Anything else is `404`, a path under `/api` included, so a mistyped API path is never
answered with the page.

## Sessions and other sites

The web app keeps no token: signing in with `X-Client: app` puts the session in an `HttpOnly`
cookie (`app_name_session_app`, `SameSite=Strict`, `Path=/api`) that no script on the page can
read, and the cookie counts only on a request that sends `X-Client` too. A browser sends the cookie
whatever page caused the request, so two guards stand in front (`state.rs`, `lib.rs`):

- **The header.** A form on another site cannot set `X-Client`, and its script can only with this
  server's consent (CORS), which it never gives. **Never add a CORS layer that lets another origin
  in**: with one, the cookie is that origin's to use.
- **The guard** (`sokkel-accounts`' `CrossSiteGuard`, in front of every route): a request another
  site caused (`Sec-Fetch-Site`, or an `Origin` that is not this host) that may change something
  and has no bearer token is refused (`cross_site`), signing in included, and so is a live feed
  handshake whose `Origin` is not its `Host`. `server.allowed_hosts` adds a host allowlist (`421
  unknown_host`), for a server on loopback or a private network.

A proxy in front must pass `Host` on as the browser sent it (the dev server's proxy does, with
`changeOrigin` off), or the live feed is refused. `Secure` is set on the cookie when the request
came over HTTPS, or always with `server.secure_cookies`. Scripts, tests and other clients send
`Authorization: Bearer` instead, which the guard leaves alone.

## Where a change goes

- **A rule** (what is allowed, what a value may be): the domain crate, with a unit test there.
- **A new resource**: its types, refusals, port and use cases in the domain crate; a migration;
  the port's Postgres side in `store.rs`; the routes in a new `http/` module with
  `#[utoipa::path]` on each; integration tests in `tests/`; `make api`; the page in the web app.
- **An error code**: the domain's refusal, its status and code in `http/error.rs`, a row in
  `docs/api.md` (a test fails without it).
- **A setting**: a field in `config.rs` with its doc comment and default, then `make examples`.
- **A word in the app**: `words.ts`.

## The sokkel libraries

| Library | Used for |
|---|---|
| `sokkel-accounts` | Accounts, passwords, sessions, the sign-in lockout and roles, in its own tables; the session cookie and the guard against requests from other sites |
| `sokkel-live` | The live feed (`http/live.rs`): a hub with a topic per account, and the WebSocket, driven through the `Feed` trait; an open feed's session is looked up again every 30 seconds, so it closes after a sign-out |
| `sokkel-problems` | Errors as RFC 9457 problems with stable codes, and their OpenAPI schema |
| `sokkel-settings` | The typed settings and their example files |
| `sokkel-telemetry` | The log, OTLP export, and the HTTP layer's spans and metrics |
| `sokkel-webapps` | The web app's build compiled into the binary and served at `/`: its cache rules and its page's Content-Security-Policy |
| sokkel-ui | Every part of the web app |

More are there when needed: `sokkel-money` (amounts in minor units with a currency),
`sokkel-ledger` (double-entry books), `sokkel-jobs` (background work on Postgres) and
`sokkel-roads` (street graphs and routes). Add one to `Cargo.toml` beside the others.
