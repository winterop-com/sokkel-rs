# Rules for agents

App Name is a Rust backend and a web app on the sokkel foundation: the `sokkel-*` crates for the
server, sokkel-ui for the app. `docs/index.md` lists the documents; `docs/decisions.md` says what
was decided and why. Read both before starting work.

## The backend

- A Cargo workspace in `crates/`: `app-name-domain` holds the rules, with their tests and no I/O
  (no SQL, no HTTP, no clock), and `app-name-server` everything around them (axum, the API,
  Postgres, settings, telemetry). A rule goes in the domain crate, never in a handler.
  `docs/architecture.md` says where things go.
- Every route is described with utoipa (`#[utoipa::path]`) and registered with `routes!`, so the
  OpenAPI document is complete; the web app's types are generated from it (`make api`) and
  committed. A change to the API regenerates them in the same change.
- Database changes are new files in `migrations/` (sqlx), never edits to an applied one.
- Queries are runtime-checked `sqlx::query*` with integration tests over the real database
  (`#[sqlx::test]`, a fresh database per test), not compile-time macros.
- Errors leave as problems (`sokkel-problems`): a status, a stable `code` an app can branch on,
  and a message. Every code is in `docs/api.md`.
- Settings are one typed struct (`sokkel-settings`); the example files are generated from it
  (`make examples`) and a test fails when they fall behind.
- The web app's session is in an `HttpOnly` cookie, guarded against requests from other sites
  (`docs/architecture.md`, "Sessions and other sites"). Never add a CORS layer that lets another
  origin in, and never take the guard off a route that reads the session.
- The web app's session is in an `HttpOnly` cookie, guarded against requests from other sites
  (`docs/architecture.md`, "Sessions and other sites"). Never add a CORS layer that lets another
  origin in, and never take the guard off a route that reads the session.

## The web app

- `web/` is a Bun workspace: `apps/app` and `packages/api` (the generated types and the client,
  on `@winterop-com/sokkel-api`).
  The app installs sokkel-ui from GitHub Packages at one pinned version and imports only its
  public entry points.
- Words are kept in one place (`words.ts`); a new word goes there, never inline in a component.
- A part the app needs that sokkel-ui lacks, or a gap in a sokkel crate, is written down in
  `docs/library-gaps.md` and goes into the library as a generic part (never named for this
  product), not into this repository.

## Work and git

- `make check` before every commit: fmt, clippy with warnings denied, the docs, the tests (they
  need `make db`), the API types up to date, and the web app's type checks and build.
- Work on a branch with a PR; merge when the checks pass. Stage named paths, never everything.
- Conventional commits (`feat:`, `fix:`, `docs:`, `chore:`, `refactor:`), no attribution lines,
  no emojis anywhere, American English.
- Secrets come from the environment. Never write a key or a token into the repository or to disk.
