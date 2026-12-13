# Architecture

What the code is, and where a change goes.

## The pieces

| Piece | What it holds |
|---|---|
| `crates/app-name-domain` | The rules, with no I/O: types that cannot hold a bad value (`Title`, `Text`), the refusals (`NoteError`), the ports storage is reached through (`ports::Notes`), and the use cases (`use_cases::write`, `use_cases::latest`) |
| `crates/app-name-server` | Everything around the rules: the HTTP API (`http/`), Postgres (`store.rs`), accounts (`sokkel-accounts`), settings (`config.rs`), telemetry (`telemetry.rs`) and the binary (`main.rs`) |
| `migrations/` | The database's tables, one file per change, applied at start-up after the accounts' own |
| `web/packages/api` | The OpenAPI document, the types generated from it, and this API's calls, codes, languages and live messages on `@winterop-com/sokkel-api` (the client, problems, the session, the live feed) |
| `web/apps/app` | The web app on sokkel-ui: the sign-in screen, the frame, the pages |

## A request's path

A handler in `crates/app-name-server/src/http/` reads the request: its body through the
extractors in `extract.rs` (so a body that does not read is a problem like any other), and for a
route that needs a session, the bearer token, which `sokkel-accounts`' `SignedIn` extractor turns
into the caller. It calls one use case of the domain over the Postgres adapter, and turns the
result into JSON, or a refusal into a problem through the table in `error.rs`.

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
| `sokkel-accounts` | Accounts, passwords, sessions, the sign-in lockout and roles, in its own tables |
| `sokkel-live` | The live feed (`http/live.rs`): a hub with a topic per account, and the WebSocket, driven through the `Feed` trait |
| `sokkel-problems` | Errors as RFC 9457 problems with stable codes, and their OpenAPI schema |
| `sokkel-settings` | The typed settings and their example files |
| `sokkel-telemetry` | The log, OTLP export, and the HTTP layer's spans and metrics |
| sokkel-ui | Every part of the web app |

More are there when needed: `sokkel-money` (amounts in minor units with a currency),
`sokkel-ledger` (double-entry books), `sokkel-jobs` (background work on Postgres) and
`sokkel-roads` (street graphs and routes). Add one to `Cargo.toml` beside the others.
