# Architecture

What the code is, and where a change goes.

## The pieces

| Piece | What it holds |
|---|---|
| `crates/app-name-domain` | The rules, with no I/O. Types that cannot hold a bad value (`Title`, `Text`), and the refusals (`NoteError`). The ports to storage (`ports::Notes`), and the use cases (`use_cases::write`, `use_cases::latest`) |
| `crates/app-name-server` | Everything around the rules: the HTTP API (`http/`), Postgres (`store.rs`), accounts (`sokkel-accounts`), settings (`config.rs`), telemetry (`telemetry.rs`). Also the build of the web app served at `/` (`web.rs`) and the binary (`main.rs`) |
| `migrations/` | The tables of the database, one file per change, applied at start-up after the accounts' own |
| `web/packages/api` | The OpenAPI document and the types generated from it. The calls, codes, languages and live messages of this API on `@winterop-com/sokkel-api` (the client, problems, the session, the live feed) |
| `web/apps/app` | The web app on sokkel-ui: the sign-in screen, the frame, the pages. It is built into `dist/`, which the server serves |

## A request's path

1. A request first passes the guard against requests that another site causes (below).
2. A handler in `crates/app-name-server/src/http/` reads the request. It reads the body through the
   extractors in `extract.rs`, so a body that does not read is a problem like any other.
3. If the route needs a session, `sokkel-accounts`' `SignedIn` extractor reads the bearer token or
   the session cookie of the web app. It turns this into the caller.
4. The handler calls one use case of the domain over the Postgres adapter.
5. The handler turns the result into JSON, or a refusal into a problem through the table in
   `error.rs`.

If no route answers a request, it goes to the web app (`web.rs`). The answer is a file of the build,
or, for `/`, the page. The page has a Content-Security-Policy that lets it run only the scripts of
the build and connect only to this host. Anything else is `404`, and this includes a path under
`/api`. Thus an incorrect API path never gets the page as its answer.

## Sessions and other sites

The web app keeps no token. A sign-in with `X-Client: app` puts the session in an `HttpOnly` cookie
(`app_name_session_app`, `SameSite=Strict`, `Path=/api`) that no script on the page can read. The
cookie counts only on a request that sends `X-Client` too. A browser sends the cookie whatever page
caused the request, so two guards are in front (`state.rs`, `lib.rs`):

- **The header.** A form on another site cannot set `X-Client`. A script there can set it only with
  the consent of this server (CORS), which the server never gives. **Never add a CORS layer that
  lets another origin in**: with one, that origin can use the cookie.
- **The guard** (`sokkel-accounts`' `CrossSiteGuard`, in front of every route). It refuses
  (`cross_site`):
  - a request that another site caused (`Sec-Fetch-Site`, or an `Origin` that is not this host), if
    it may change something and has no bearer token. This includes sign-in.
  - a live feed handshake whose `Origin` is not its `Host`.

`server.allowed_hosts` adds a host allowlist (`421 unknown_host`) to the guard, for a server on
loopback or a private network.

The page of the API reference (`/api/docs`) loads a script from another host. That script is on
this host for the browser, so the guards do not stop it. Thus the page is off by default
(`server.api_reference`, `docs/development.md`).

A proxy in front must pass `Host` on as the browser sent it, or the live feed is refused. The proxy
of the dev server does this, with `changeOrigin` off. `Secure` is set on the cookie when the request
came over HTTPS, or always with `server.secure_cookies`. Scripts, tests and other clients send
`Authorization: Bearer` instead, and the guard leaves these alone.

## Where a change goes

- **A rule** (what is allowed, what a value may be): the domain crate, with a unit test there.
- **A new resource**:
  - its types, refusals, port and use cases in the domain crate
  - a migration
  - the Postgres side of the port in `store.rs`
  - the routes in a new `http/` module, with `#[utoipa::path]` on each
  - integration tests in `tests/`
  - `make api`
  - the page in the web app
- **An error code**: the domain's refusal, its status and code in `http/error.rs`, and a row in
  `docs/api.md` (a test fails without it).
- **A setting**: a field in `config.rs` with its doc comment and default, then `make examples`.
- **A word in the app**: `words.ts`.

## The sokkel libraries

| Library | Used for |
|---|---|
| `sokkel-accounts` | Accounts, passwords, sessions, the sign-in lockout and roles, in its own tables. The session cookie, and the guard against requests from other sites |
| `sokkel-live` | The live feed (`http/live.rs`): a hub with a topic per account, and the WebSocket, driven through the `Feed` trait. The server looks up the session of an open feed again every 30 seconds, so the feed closes after a sign-out |
| `sokkel-problems` | Errors as RFC 9457 problems with stable codes, and their OpenAPI schema |
| `sokkel-settings` | The typed settings and their example files |
| `sokkel-telemetry` | The log, OTLP export, and the HTTP layer's spans and metrics |
| `sokkel-webapps` | The build of the web app, compiled into the binary and served at `/`: its cache rules and its page's Content-Security-Policy |
| sokkel-ui | Every part of the web app |

There are more, for when you need them: `sokkel-money` (amounts in minor units with a currency),
`sokkel-ledger` (double-entry books), `sokkel-jobs` (background work on Postgres) and `sokkel-roads`
(street graphs and routes). Add one to `Cargo.toml` beside the others.
