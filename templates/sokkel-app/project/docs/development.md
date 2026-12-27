# Development

How to set up a machine for App Name, run it, change it and get a change merged. The rules that
every change follows are in `AGENTS.md`.

## What you need

| Tool | Why |
|---|---|
| Rust, stable, with `rustfmt` and `clippy` | The server ([rustup](https://rustup.rs)); edition 2024 |
| [Bun](https://bun.sh) | The web packages, the dev server and the build |
| Docker | Postgres (`make db`) and the local telemetry stack (`make observe`) |
| The GitHub CLI, `gh`, signed in | To read sokkel-ui from GitHub Packages |
| `curl` | `make demo` uses it to wait for the server |

### The sokkel crates and sokkel-api

<!-- sokkel:path { -->
The server depends on the `sokkel-*` crates by path, from a checkout of their repository beside this
one. The paths are in `Cargo.toml`'s `[workspace.dependencies]`. `scripts/new-project.sh` wrote them
when the project was made. `@winterop-com/sokkel-api`, the generic half of the web client, comes
from the same checkout (`web/packages/sokkel-api`). It is a `file:` dependency in
`web/packages/api/package.json`.

Keep that checkout where the paths say, and pull it when you want its changes. Nothing is pinned but
the checkout itself. Cargo reads the changes of the crates at the next build. bun copies sokkel-api
when it installs, so its changes arrive with the next `make web`.

In CI, the `rust` and `web` jobs clone that repository to the same place first. The `SOKKEL_TOKEN`
secret is a token that may read it.

You can also depend on a release. If you do, these things change:

- The path of each crate becomes a git dependency on their repository with a `tag`. The crates are
  not on crates.io.
- `@winterop-com/sokkel-api` gets the same version and comes from GitHub Packages, as sokkel-ui does.
- Remove the CI steps that clone the repository.

Nothing else changes: the names and APIs are the same.
<!-- sokkel:path } -->
<!-- sokkel:release { -->
The server depends on the `sokkel-*` crates at a release: a git dependency with a `tag`, in
`Cargo.toml`'s `[workspace.dependencies]`. The crates are not on crates.io.
`@winterop-com/sokkel-api`, the generic half of the web client, comes from GitHub Packages, as
sokkel-ui does. Its version is in `web/packages/api/package.json`.

All crates and sokkel-api have one version. To move to a new one:

1. Read "Upgrading to" for the new version in the README of sokkel-rs.
2. Change the `tag` of each crate in `Cargo.toml`.
3. Change the version of `@winterop-com/sokkel-api` in `web/packages/api/package.json`.
4. Run `make web`, and then `make check`.
5. Commit `Cargo.lock` and `web/bun.lock` with the change.

To try a change of the libraries before its release, add a `[patch]` section with the path of your
checkout to `Cargo.toml`. Remove it before you commit.
<!-- sokkel:release } -->

### sokkel-ui and GitHub Packages

sokkel-ui, the component library of the web app, is published to GitHub Packages. You need a token
even to read from it. `web/.npmrc` points the `@winterop-com` scope there and reads the token from
the `NODE_AUTH_TOKEN` environment variable. Give the token in the environment of the one command
that needs it, never in a file:

```sh
cd web && NODE_AUTH_TOKEN=$(gh auth token) bun install
```

`make web` does exactly that. If the install is refused with 401 or 403, your `gh` token does not
have the packages scope. To add it, run `gh auth refresh --scopes read:packages`.

## The first run

```sh
make db        # Postgres in Docker, on 127.0.0.1:54330
make web       # the web packages
make migrate   # the tables
make server    # the API on http://127.0.0.1:8080, its reference at /api/docs
cd web && bun run dev    # the app on http://localhost:5173
```

`make demo` does all of it on a database of its own (`app_name_demo`), with a demo account. Ctrl-C
stops it all.

## The web app in the binary

The server serves the build of the web app at `/`, beside the API (`src/web.rs`, on
`sokkel-webapps`).

- `bun run build` in `web/` writes the build to `web/apps/app/dist`.
- `make build` does this, and then builds a release binary, `target/release/app-name`, with the
  files compiled in.
- A debug build (`make server`) reads the files from the folder. After `bun run build`, the server
  shows the new build, and you do not build the server again.
- Before the app is built, the server serves the API alone.

During development the dev server (`bun run dev`) is quicker, because it reloads on every change.

The page is `no-cache`. Its files under `assets/` have names that come from their contents, and are
kept for a year. A path under `/api` that the API does not answer is `404`, never the page.

The page carries a Content-Security-Policy. It permits the scripts of the build, the inline script
by its hash, and requests to this host alone. No page may frame it. If an app loads from another
host (a map's tiles), name the host in `web::policy`.

## Commands

`make help` lists them. The binary, `app-name`, has these:

| Command | What it does |
|---|---|
| `app-name serve` | Migrate and serve (the default) |
| `app-name migrate` | Make the database if it is not there, and migrate it |
| `app-name grant <email> <role>` | Give an account a role: `member` or `admin` |
| `app-name openapi` | Print the OpenAPI document (`make api` writes it and the types) |
| `app-name config explain` | Every setting, its value (secrets redacted) and where it came from |
| `app-name config template [toml\|yaml\|env]` | An example settings file |

`app-name serve` stops at SIGTERM and at Ctrl-C. It closes the open live feeds, and the open
requests get time to end. The setting `server.stop_seconds` (25 by default) limits that time. After
it, the server stops and cuts the connections that are still open.

## Settings

The settings of the server are one typed struct, `crates/app-name-server/src/config.rs`. The server
reads them from these sources, and each source overrides the one before it:

1. the defaults
2. `.env`
3. `app-name.toml` or `app-name.yaml` (or the file that `APP_NAME_CONFIG` names)
4. a secrets directory (`APP_NAME_SECRETS_DIR`, or `/run/secrets`)
5. the environment (`APP_NAME_SERVER__LISTEN`, and `DATABASE_URL` for the database)
6. the flags

`app-name.example.toml`, `app-name.example.yaml` and `.env.example` list every setting. They are
generated (`make examples`), and a test fails when they are behind the struct.

## The API reference

`/api/docs` shows the API reference. It is off by default, and the address then answers `404`. The
setting `server.api_reference` (`APP_NAME_SERVER__API_REFERENCE=true`) turns it on. `make server`
and `make demo` turn it on.

Keep it off in production. The page loads its script from a public CDN (`cdn.jsdelivr.net`), and
the version of the script is not fixed. The script runs on the host of the API. Thus it can make
requests as the person who opens the page. `/api/openapi.json` has the same document and loads
nothing.

## Telemetry

The server logs to standard error. With `OTEL_EXPORTER_OTLP_ENDPOINT` set, it also sends traces,
metrics and logs over OTLP. These are a span per request named by its route, the `http.server.*`
metrics, and its own spans and events.

`make observe` starts Grafana's all-in-one stack locally (Grafana on http://127.0.0.1:3000, OTLP on
4318). `make demo` sends to it when it is up.

## Tests

`make test` runs every Rust test. The tests of the server (`crates/app-name-server/tests/`) drive
the real router over a fresh Postgres database each (`#[sqlx::test]`), so they need `make db`. They
take turns with the tests of other checkouts through a lock (`scripts/one-at-a-time.sh`), because
test databases have the names of the tests. The tests in `tests/stop.rs` start the binary and send
it SIGTERM and Ctrl-C.

`bun test` in `web/packages/api` runs the tests of the API package, such as the sign-out
(`src/sign-out.test.ts`). `make check` runs them with the type checks.

## The database

Make each change as a new file in `migrations/`. Never edit a file that has been applied. The tables
of the accounts come from `sokkel-accounts`' own migrations. These run first, in their own history
table (`_sokkel_accounts_migrations`). A table of yours may refer to `sokkel_accounts (id)`.

## Changing the API

Every route has `#[utoipa::path]` and is registered with `routes!`. After a change, run `make api`.
It writes `web/packages/api/openapi.json` and the TypeScript types beside it. Commit them with the
change (`make check` fails when they are behind).
