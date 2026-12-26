# Rules for agents

App Name is a Rust backend and a web app on the sokkel foundation: the `sokkel-*` crates for the
server, sokkel-ui for the app. `docs/index.md` lists the documents. `docs/decisions.md` says what
was decided and why. Read both before you start work.

## The backend

- The backend is a Cargo workspace in `crates/`. `app-name-domain` holds the rules, with their tests
  and no I/O (no SQL, no HTTP, no clock). `app-name-server` holds everything around them (axum, the
  API, Postgres, settings, telemetry). Put a rule in the domain crate, never in a handler.
  `docs/architecture.md` says where things go.
- Describe every route with utoipa (`#[utoipa::path]`) and register it with `routes!`, so the
  OpenAPI document is complete. The types of the web app are generated from it (`make api`) and
  committed. If you change the API, generate them again in the same change.
- Make database changes as new files in `migrations/` (sqlx). Never edit an applied one.
- Write queries as runtime-checked `sqlx::query*`, with integration tests over the real database
  (`#[sqlx::test]`, a fresh database per test). Do not use compile-time macros.
- Send errors as problems (`sokkel-problems`): a status, a stable `code` that an app can branch on,
  and a message. Every code is in `docs/api.md`.
- Settings are one typed struct (`sokkel-settings`). The example files are generated from it
  (`make examples`), and a test fails when they are behind.
- The session of the web app is in an `HttpOnly` cookie, guarded against requests from other sites
  (`docs/architecture.md`, "Sessions and other sites"). Never add a CORS layer that lets another
  origin in. Never take the guard off a route that reads the session.
- The session of the web app is in an `HttpOnly` cookie, guarded against requests from other sites
  (`docs/architecture.md`, "Sessions and other sites"). Never add a CORS layer that lets another
  origin in. Never take the guard off a route that reads the session.

## The web app

- `web/` is a Bun workspace: `apps/app` and `packages/api` (the generated types and the client, on
  `@winterop-com/sokkel-api`). The app installs sokkel-ui from GitHub Packages at one pinned version
  and imports only its public entry points.
- Words are kept in one place (`words.ts`). Put a new word there, never inline in a component.
- If the app needs a part that sokkel-ui lacks, or there is a gap in a sokkel crate, write it down
  in `docs/library-gaps.md`. The part goes into the library as a generic part (never named for this
  product), not into this repository.

## Work and git

- Run `make check` before every commit. It checks fmt, clippy with warnings denied, the docs and the
  tests (they need `make db`). It also checks that the API types are up to date, and the web app's
  type checks and build.
- Work on a branch with a PR. Merge when the checks pass. Stage named paths, never everything.
- Use conventional commits (`feat:`, `fix:`, `docs:`, `chore:`, `refactor:`), no attribution lines,
  no emojis anywhere, and American English.
- Secrets come from the environment. Never write a key or a token into the repository or to disk.
