# Development

How to set up a machine for App Name, run it, change it and get a change merged. The rules every
change follows are in `AGENTS.md`.

## What you need

| Tool | Why |
|---|---|
| Rust, stable, with `rustfmt` and `clippy` | The server ([rustup](https://rustup.rs)); edition 2024 |
| [Bun](https://bun.sh) | The web packages, the dev server and the build |
| Docker | Postgres (`make db`) and the local telemetry stack (`make observe`) |
| The GitHub CLI, `gh`, signed in | Reading sokkel-ui from GitHub Packages |
| `curl` | `make demo` waits on the server with it |

### The sokkel crates and sokkel-api

The server depends on the `sokkel-*` crates by path, from a checkout of the repository that
holds them beside this one: the paths are in `Cargo.toml`'s `[workspace.dependencies]`, written
by `scripts/new-project.sh` when the project was made. The web client's generic half,
`@winterop-com/sokkel-api`, comes from the same checkout (`web/packages/sokkel-api`), as a
`file:` dependency in `web/packages/api/package.json`. Keep that checkout where the paths say, and
pull it when you want their changes; nothing is pinned but the checkout itself. Cargo reads the
crates' changes at the next build; bun copies sokkel-api when it installs, so its changes arrive
with the next `make web`.

In CI, the `rust` and `web` jobs clone that repository to the same place first; the
`SOKKEL_TOKEN` secret is a token that may read it.

Once they are published, the paths become versions (`sokkel-settings = "0.1"`, or a git
dependency on their repository with a `tag`; `"@winterop-com/sokkel-api": "0.1.0"` from GitHub
Packages, as sokkel-ui is), the CI step that clones them goes, and nothing else changes: the
names and APIs are the same.

### sokkel-ui and GitHub Packages

The web app's component library, sokkel-ui, is published to GitHub Packages, which wants a token
even to read. `web/.npmrc` points the `@winterop-com` scope there and reads the token from the
`NODE_AUTH_TOKEN` environment variable. Give it the token in the environment of the one command
that needs it, never in a file:

```sh
cd web && NODE_AUTH_TOKEN=$(gh auth token) bun install
```

`make web` does exactly that. If the install is refused with 401 or 403, your `gh` token lacks the
packages scope; `gh auth refresh --scopes read:packages` adds it.

## The first run

```sh
make db        # Postgres in Docker, on 127.0.0.1:54330
make web       # the web packages
make migrate   # the tables
make server    # the API on http://127.0.0.1:8080, its reference at /api/docs
cd web && bun run dev    # the app on http://localhost:5173
```

`make demo` does all of it on a database of its own (`app_name_demo`), with a demo account, and
stops it all on Ctrl-C.

## The web app in the binary

The server serves the web app's build at `/`, beside the API (`src/web.rs`, on `sokkel-webapps`):
`bun run build` in `web/` writes it to `web/apps/app/dist`, and `make build` builds it and then a
release binary, `target/release/app-name`, with the files compiled in. A debug build (`make
server`) reads them from the folder, so after `bun run build` the server shows the new build
without building again; before the app is built it serves the API alone. During development the
dev server (`bun run dev`) is quicker, as it reloads on every change.

The page is `no-cache` and its files under `assets/`, named after their contents, are kept a year.
A path under `/api` the API does not answer is `404`, never the page. The page carries a
Content-Security-Policy: the build's scripts and its inline one by its hash, requests to this host
alone, and no page may frame it. An app that loads from another host (a map's tiles) names it in
`web::policy`.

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

## Settings

The server's settings are one typed struct, `crates/app-name-server/src/config.rs`, read from (each
over the one before) the defaults, `.env`, `app-name.toml` or `app-name.yaml` (or the file
`APP_NAME_CONFIG` names), a secrets directory (`APP_NAME_SECRETS_DIR`, or `/run/secrets`), the
environment (`APP_NAME_SERVER__LISTEN`, and `DATABASE_URL` for the database), and the flags.
`app-name.example.toml`, `app-name.example.yaml` and `.env.example` list every setting; they are
generated (`make examples`), and a test fails when they fall behind the struct.

## Telemetry

The server logs to standard error. With `OTEL_EXPORTER_OTLP_ENDPOINT` set it also sends traces,
metrics and logs over OTLP: a span per request named by its route, the `http.server.*` metrics,
and its own spans and events. `make observe` starts Grafana's all-in-one stack locally
(Grafana on http://127.0.0.1:3000, OTLP on 4318); `make demo` sends to it when it is up.

## Tests

`make test` runs every Rust test. The server's (`crates/app-name-server/tests/`) drive the real
router over a fresh Postgres database each (`#[sqlx::test]`), so they need `make db`. They take
turns with other checkouts' through a lock (`scripts/one-at-a-time.sh`), since test databases are
named after the tests.

## The database

Each change is a new file in `migrations/`, never an edit to one that has been applied. The
accounts' tables come from `sokkel-accounts`' own migrations, which run first, in their own
history table (`_sokkel_accounts_migrations`); a table of yours may refer to
`sokkel_accounts (id)`.

## Changing the API

Every route has `#[utoipa::path]` and is registered with `routes!`. After a change, `make api`
writes `web/packages/api/openapi.json` and the TypeScript types beside it; commit them with the
change (`make check` fails when they are behind).
