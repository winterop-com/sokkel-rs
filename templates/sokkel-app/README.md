# The sokkel template

The start of a new product on the sokkel foundation: a Rust server on the `sokkel-*` crates and a
web app on sokkel-ui. It has the tooling, CI, rules for agents and documents that a project needs on
its first day. `project/` is the project itself, with placeholders for its name.
`scripts/new-project.sh` makes a copy with your name.

## What you get

- **The server** (`crates/<name>-server`):
  - axum, with every route described by utoipa and registered with `routes!`
  - the OpenAPI document, and its reference at `/api/docs` (off by default, on in `make server`
    and `make demo`)
  - Postgres through sqlx, with a first migration
  - accounts from `sokkel-accounts`: sign up, sign in with the lockout, sign out, who is signed in,
    roles, `grant`
  - errors as problems with stable codes from `sokkel-problems`, each listed in `docs/api.md`
  - typed settings from `sokkel-settings` (`<name>.toml` or `.yaml`, `.env`, a secrets directory,
    the environment, the flags). There are `config explain` and `config template`, and example files
    that a test keeps current
  - telemetry from `sokkel-telemetry`, over OTLP when an endpoint is set
  - `/api/health`
  - a stop at SIGTERM or Ctrl-C that closes the live feeds and has a time limit
    (`server.stop_seconds`)
  - a live feed at `/api/live` on `sokkel-live`: a WebSocket that tells the open apps of each
    account about its new notes
  - the build of the web app, compiled into the binary and served at `/` by `sokkel-webapps`. Its
    page is under a Content-Security-Policy
- **The rules** (`crates/<name>-domain`): one example resource, notes, with no I/O. It has validated
  types, its refusals, a port for storage and two use cases. The server implements the port over
  Postgres.
- **The tests**:
  - unit tests in the domain
  - integration tests over a fresh database each (`#[sqlx::test]`) for health, accounts, the
    lockout, notes and refusals. They also test the live feed (over a real socket) and the web app
    served beside the API
  - tests that every operation is documented and every error code is in the guide
  - the tests of the settings
  - tests of the stop, which run the binary and send it SIGTERM and Ctrl-C
  - a test of the sign-out in `web/packages/api` (`bun test`)
- **The web app** (`web/`), a Bun workspace:
  - `apps/app` is on sokkel-ui. It has the sign-in screen, which can also make an account, and
    `Shell` with the rail, the top bar and a status line on `/api/health`. A page lists your notes,
    with a form to write one, and the live feed keeps it current.
  - `packages/api` has the types that openapi-typescript generates, and the calls, codes and
    languages of this API. It is on `@winterop-com/sokkel-api`: the typed client that sends the
    session, problems, the session store, the live feed's client, the language choice and
    sokkel-ui's catalogs.
  - Words are in `words.ts`, in English only, in a shape that can take more languages.
  - sokkel-ui comes from GitHub Packages, with `NODE_AUTH_TOKEN` from the environment only.
- **The tooling**:
  - a Makefile (`db`, `migrate`, `server`, `build`, `demo`, `observe`, `api`, `check`, `test`). The
    tests take turns through `scripts/one-at-a-time.sh`
  - `compose.yaml` (Postgres, and Grafana's OpenTelemetry stack under the `observability` profile)
  - `demo/run.sh`
  - GitHub Actions with `rust` and `web` jobs
  - `.gitignore`, `clippy.toml`, and the workspace's lints
- **The documents**:
  - `AGENTS.md` (and `CLAUDE.md`, the same file) with the rules: conventional commits, `make check`
    before a commit, a branch and a PR, and migrations only added. Also utoipa on every route, words
    in one place, and library gaps go to sokkel
  - `README.md` with the quick start
  - `docs/`: `index.md`, `architecture.md`, `decisions.md` (with its first entry), `development.md`,
    `library-gaps.md` and `api.md`

## Making a project

```sh
scripts/new-project.sh my-app ../my-app
scripts/new-project.sh --title "My App" --art flow-lines my-app ../my-app
```

The name is lowercase letters, digits and dashes. It becomes:

- the crates (`my-app-server`, `my-app-domain`), the binary (`my-app`), the web packages
  (`@my-app/api`, `@my-app/app`) and the settings files (`my-app.toml`)
- as `my_app`: the database, its user and the Rust paths
- as `MY_APP`: the prefix of the variables (`MY_APP_SERVER__LISTEN`)
- as the title (`My App`, or `--title`): the name that people read

`--art` picks the picture of the sign-in screen: `street-route` (the default) or `flow-lines`. The
script needs only `sh`, `sed`, `find` and `tar`. If cargo is there, the script runs `cargo fmt` on
the result, because the format follows the name.

### Where the sokkel crates and sokkel-api come from

The crates live in this repository, sokkel-rs, and are not on crates.io. `@winterop-com/sokkel-api`
(`web/packages/sokkel-api`) is published to GitHub Packages. The new project depends on a release of
both:

- a git dependency with a `tag` for each crate, in the project's `Cargo.toml`
- the same version of sokkel-api, in `web/packages/api/package.json`

The script takes the newest release that this checkout knows, so run `git fetch --tags` first.
`SOKKEL_VERSION=<version>` names another one. The script reads the template at the same tag. Thus the
project never needs a change that is not released. The template of 0.11.1 and older releases cannot do
this, and the script then stops with a message.

To work on the libraries and a project together, give a checkout:

```sh
SOKKEL_PATH=. scripts/new-project.sh my-app ../my-app
```

The project then depends on both by path, and the script uses the template of this checkout. The
paths are relative to the project (`../<this checkout>/crates/sokkel-...` for a project made beside
this checkout). They are absolute when the two share nothing but the root. The CI of the project
clones the repository to the same place (the `SOKKEL_TOKEN` secret reads it). Bun copies a `file:`
package into `node_modules` when it installs. Thus a change to sokkel-api reaches the project at its
next `make web`. Cargo reads the changes of the crates at the next build.

## What to change first

1. **The example resource.** Notes show the shape. Replace them with your first resource:
   - a new migration. Never edit `0001_notes.sql` after it is applied
   - the domain's types, refusals, port and use cases
   - `store.rs`, an `http/` module and the tests
   - `make api` and the page
2. **The ports.** Postgres is on `127.0.0.1:54330`, the server on `8080` and the app on `5173`. If
   another project uses them, change them in `compose.yaml`, the `Makefile`, `config.rs` and
   `vite.config.ts`.
3. **The roles.** `access.rs` has `member` and `admin`. Name what the people of your product may do.
4. **The mark and the words.** Change the icon of the rail and of the sign-in screen (`NotebookPen`)
   and the art. Change everything that the app says, in `words.ts`.
5. **CI.** If the project reads sokkel by path, add the `SOKKEL_TOKEN` secret. After the sokkel-ui packages grant the repository access,
   set the `SOKKEL_PACKAGES` variable to `granted`. This turns the `web` job on.
6. **The first decision.** Add the product's own reasons to `docs/decisions.md`.

## Keeping it honest

`make template-check` (`scripts/test-template.sh`) makes a project from the template in a temporary
directory. It then runs the project's `make check` against the local Postgres, in a fresh database
that it drops afterwards. `--rust-only` leaves out the web half. The build is kept in
`target/template`. The first run takes about five minutes, and later runs take less than a minute.
`scripts/test-new-project.sh` then checks a project that depends on a release.

`make template-refresh` (`scripts/refresh-template.sh`) writes the generated files of the template:
the example settings files, `openapi.json`, `schema.d.ts`, `Cargo.lock` and `bun.lock`. Run it after
you change the settings or routes of the template, or when the check says that the files are behind.

The template names no product: its words, codes and examples are generic.
