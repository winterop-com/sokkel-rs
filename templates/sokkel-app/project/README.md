# App Name

A Rust server and a web app on the sokkel foundation. It has accounts, notes (the example resource),
an API described with OpenAPI, typed settings, telemetry, and a web app on sokkel-ui.

## Quick start

You need:

- Rust (stable), [Bun](https://bun.sh) and Docker
- the GitHub CLI (`gh`), signed in
<!-- sokkel:path { -->
- a checkout of the sokkel crates where `Cargo.toml` looks for them (see
  [docs/development.md](docs/development.md))
<!-- sokkel:path } -->

```sh
make db        # Postgres in Docker, on 127.0.0.1:54330
make web       # the web packages, from GitHub Packages
make demo      # the server and the app, on a database of their own, with a demo account
```

`make demo` prints what to open: the app on http://localhost:5173 and the API reference on
http://127.0.0.1:8080/api/docs. Sign in as `demo@example.org` with the password `demo password`.

To work on your own data:

```sh
make server              # the API on http://127.0.0.1:8080
cd web && bun run dev    # the app on http://localhost:5173, handing /api to the server
```

The server also serves the built app at `/`. `make build` builds the app into a release binary,
`target/release/app-name`, that needs nothing beside it.

`make check` runs everything that CI runs. `make help` lists the rest.

## The documents

- [docs/index.md](docs/index.md): what is where.
- [docs/development.md](docs/development.md): setup, how to run and test, settings, telemetry.
- [docs/architecture.md](docs/architecture.md): the crates and the web app, and where things go.
- [docs/decisions.md](docs/decisions.md): what was decided, and why.
- [docs/library-gaps.md](docs/library-gaps.md): what the sokkel libraries lack.
- [docs/api.md](docs/api.md): the API's introduction and its error codes.
