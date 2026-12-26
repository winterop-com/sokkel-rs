# sokkel-rs

The Rust half of sokkel. It has:

- libraries for HTTP services (`crates/sokkel-*`)
- the TypeScript client of their API (`web/packages/sokkel-api`, `@winterop-com/sokkel-api`)
- the template that starts a new product on them (`templates/sokkel-app`, with
  `scripts/new-project.sh`)

`README.md` says what each crate does.

## Language

Write all text in ASD-STE100 Simplified Technical English: docs, tutorials, comments, commit
messages, pull requests, new app words and artifacts. The primary rules are:

- Write a maximum of 20 words in an instruction and 25 words in other sentences. Write a maximum of
  six sentences in a paragraph.
- Give one instruction in each sentence, in the imperative. Put the condition first.
- Use the active voice and simple tenses. Do not use contractions.
- Use common, short words. Use one word for one meaning, and the same word for the same thing.
- Do not use figures of speech. Say what a thing does.
- Do not change code, identifiers, quotations, product names and established technical terms.

## Rules the crates keep

- **A crate is named for what it does**, as `sokkel-` and a word: `sokkel-money`, never
  `sokkel-core`, `sokkel-common` or `sokkel-utils`. Do not make empty placeholder crates.
- **No product in it.** Never write the name of an app or product that uses the library, in code,
  docs, examples, tests or commit messages. Defaults are generic. The specifics of a product (its
  codes, its refusals, its words) stay in the product.
- **Documented like a library others use.** Each crate has:
  - a crate-level guide with runnable doc tests
  - an example on every public item
  - `#![warn(missing_docs)]`
  - a README
  - an `examples/` folder with at least two runnable programs

  `make doc` passes.
- **Few dependencies, each justified** in its `Cargo.toml`. Integrations (axum, utoipa, Postgres)
  are features. The core of a crate needs none of them.
- **No panicking shortcuts outside tests.** The workspace lints deny `unwrap`, `expect` and `panic`.
  A refusal is a value.
- **A crate that keeps data owns its tables and its migration history**
  (`_sokkel_<crate>_migrations`). It is tested against the real Postgres (`#[sqlx::test]`, a fresh
  database per test).
- **One version for everything.** Every crate (`version.workspace = true`) and
  `@winterop-com/sokkel-api` carry the release's version. It is set in `[workspace.package]` and in
  the package's `package.json`.
  - A release bumps both and tags `v<version>`. `make versions-check` (part of `make check`) fails
    when they differ.
  - Keep `publish = false` until the owner decides to publish. Products depend on a tag of this
    repository.

## The template

- `templates/sokkel-app/project` is the project as it will be, named `app-name` (`app_name`,
  `APP_NAME`, `App Name`). `scripts/new-project.sh` copies it and renames those everywhere.
- If you change an API of a crate that the template uses, fix the template in the same change.
  `make template-check` makes a project and runs its checks. `make template-refresh` writes its
  generated files again.

## Work and git

- Run `make check` before every commit. It checks the format, clippy with warnings denied, the docs,
  every test (they need `make db`) and the web package's check. If a change touches what the
  template uses, also run `make template-check`.
- Work on a branch with a PR. Stage named paths, never everything.
- Use conventional commits (`feat:`, `fix:`, `docs:`, `chore:`, `refactor:`), no attribution lines,
  no emojis anywhere, and American English.
- Products depend on a tag (`vX.Y.Z`): ask the owner before you tag or publish.
