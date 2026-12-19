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
| [`sokkel-accounts`](crates/sokkel-accounts) | Accounts: normalized emails, password rules and argon2id hashing, opaque sessions stored hashed, sign-in lockout, app-defined roles and a first-run claim, with Postgres storage and an axum extractor |
| [`sokkel-telemetry`](crates/sokkel-telemetry) | Logs, traces and metrics set up once: a log on stderr, and OpenTelemetry over OTLP when an endpoint is set, with an axum layer |
| [`sokkel-live`](crates/sokkel-live) | Live updates for web clients: topics, a hub that fans messages out through bounded buffers, a relay between servers (Postgres `LISTEN`/`NOTIFY`), a JSON envelope, and an axum WebSocket handler with heartbeats and close codes |
| [`sokkel-roads`](crates/sokkel-roads) | Street graphs from OpenStreetMap: shortest and fastest routes by A*, snapping to streets, street names, a compact file format, and an Overpass fetcher |
| [`sokkel-jobs`](crates/sokkel-jobs) | A durable background job queue on Postgres: typed jobs, workers, retries and schedules, enqueued in the caller's own transaction |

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
sokkel-problems = { git = "https://github.com/winterop-com/sokkel-rs", tag = "v0.4.0", features = ["utoipa"] }
sokkel-settings = { git = "https://github.com/winterop-com/sokkel-rs", tag = "v0.4.0" }
```

To try a change to the crates in a product before it is tagged, point Cargo at a checkout:

```toml
[patch."https://github.com/winterop-com/sokkel-rs"]
sokkel-problems = { path = "../sokkel-rs/crates/sokkel-problems" }
```

`@winterop-com/sokkel-api` is published to GitHub Packages, as sokkel-ui is:
`"@winterop-com/sokkel-api": "0.4.0"`, with the `@winterop-com` scope pointed at
`https://npm.pkg.github.com`.

## Upgrading to 0.4.0

`@winterop-com/sokkel-api` can hold a session a server keeps in an `HttpOnly` cookie, with no
token in the page (its README, "A session in a cookie"). One thing changes:

- **`Session.token` is optional.** Code that reads `session.token` as a `string` now sees
  `string | undefined`: pass it on as `session?.token ?? null`, as the template does, or give the
  client `cookieSession` and keep no token. The crates are as they were.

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
