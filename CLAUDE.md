# sokkel-rs

The Rust half of sokkel: libraries for HTTP services (`crates/sokkel-*`), the TypeScript client of
their API (`web/packages/sokkel-api`, `@winterop-com/sokkel-api`), and the template that starts a
new product on them (`templates/sokkel-app`, with `scripts/new-project.sh`). `README.md` says what
each crate does.

## Rules the crates keep

- **A crate is named for what it does**, as `sokkel-` and a word: `sokkel-money`, never
  `sokkel-core`, `sokkel-common` or `sokkel-utils`. No empty placeholder crates.
- **No product in it.** Never write the name of an app or product that uses the library, in code,
  docs, examples, tests or commit messages. Defaults are generic, and a product's specifics (its
  codes, its refusals, its words) stay in the product.
- **Documented like a library others use**: a crate-level guide with runnable doc tests, an
  example on every public item, `#![warn(missing_docs)]`, a README, and an `examples/` folder with
  at least two runnable programs. `make doc` passes.
- **Few dependencies, each justified** in its `Cargo.toml`. Integrations (axum, utoipa, Postgres)
  are features; a crate's core needs none of them.
- **No panicking shortcuts outside tests** (the workspace lints deny `unwrap`, `expect`, `panic`):
  a refusal is a value.
- **A crate that keeps data owns its tables and its migration history** (`_sokkel_<crate>_migrations`),
  and is tested against the real Postgres (`#[sqlx::test]`, a fresh database per test).
- **One version for everything**: every crate (`version.workspace = true`) and
  `@winterop-com/sokkel-api` carry the release's version, set in `[workspace.package]` and in the
  package's `package.json`. A release bumps both and tags `v<version>`; `make versions-check`
  (part of `make check`) fails when they differ. `publish = false` until the owner decides to
  publish; products depend on a tag of this repository.

## The template

- `templates/sokkel-app/project` is the project as it will be, named `app-name` (`app_name`,
  `APP_NAME`, `App Name`); `scripts/new-project.sh` copies it and renames those everywhere.
- A change to a crate's API that the template uses is fixed in the template in the same change;
  `make template-check` makes a project and runs its checks, and `make template-refresh` writes its
  generated files again.

## Work and git

- `make check` before every commit: format, clippy with warnings denied, the docs, every test
  (they need `make db`) and the web package's check. Run `make template-check` when a change
  touches what the template uses.
- Work on a branch with a PR. Stage named paths, never everything.
- Conventional commits (`feat:`, `fix:`, `docs:`, `chore:`, `refactor:`), no attribution lines,
  no emojis anywhere, American English.
- A tag (`vX.Y.Z`) is what products depend on: ask the owner before tagging or publishing.
