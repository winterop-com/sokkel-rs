# sokkel-webapps

Web apps built into the binary, served beside the API, so one artifact
holds the server and the apps that match it. A `WebApp` is one build
(Vite's `dist/`, say) and how its files are answered; `WebApps` says which
app answers which host and path. Client routes get the app's
`index.html`, a missing file is `404` (never a page), hashed assets are
kept for good and everything else is checked again, and every page carries
a Content-Security-Policy that lets in its own inline scripts by their
hash.

- [Quick start](#quick-start)
- [What a request gets](#what-a-request-gets)
- [The policy](#the-policy)
- [Several apps, and hosts of their own](#several-apps-and-hosts-of-their-own)
- [With the session cookie and the cross-site guard](#with-the-session-cookie-and-the-cross-site-guard)
- [Where the files come from](#where-the-files-come-from)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Not included](#not-included)

The API documentation (`cargo doc -p sokkel-webapps --open`) is the full
guide, with a tested example for every item.

## Quick start

Embed the build with rust-embed's derive, re-exported so the program needs
no dependency of its own on it, and hand the apps to the API's router as
its fallback:

```rust
use axum::{Router, routing::get};
use sokkel_webapps::rust_embed::Embed;
use sokkel_webapps::{Policy, WebApp, WebApps};

/// The web app's build. `allow_missing` builds the server before the web
/// app is built; it then serves the API alone.
#[derive(Embed)]
#[folder = "../../web/apps/app/dist"]
#[allow_missing = true]
#[crate_path = "sokkel_webapps::rust_embed"]
struct Build;

let web = WebApp::embedded::<Build>().policy(Policy::new().connect("https://tiles.example.org"));
let app: Router = Router::new()
    .route("/api/health", get(|| async { "ok" }))
    .fallback_service(WebApps::new().at("/", web));
```

## What a request gets

| Request | Answer |
|---|---|
| A file of the build: `/assets/index-4f2a1c.js` | The file, `Cache-Control: public, max-age=31536000, immutable` |
| `/`, or any other file: `/favicon.svg` | The file, `Cache-Control: no-cache` |
| A route of the app: `/notes/7` | `index.html`, `no-cache` |
| A missing file under `assets/`: `/assets/old-chunk.js` | `404` |
| A missing name with an extension: `/favicon.ico` | `404`, unless under one of `client_routes` |
| Anything under `/api` the API does not answer | `404` (`WebApps::reserve` adds paths) |
| An app's path without its slash: `/admin` | `308` to `/admin/` |
| Not `GET` or `HEAD` | `405` |

Every file has its `Content-Type` (with a charset for text), an `ETag`
(`If-None-Match` gets `304`), `X-Content-Type-Options: nosniff` and
`Cross-Origin-Resource-Policy: same-origin`. A page (an HTML file, and
`index.html` for a route) has its `Content-Security-Policy`,
`Referrer-Policy: same-origin`, `Cross-Origin-Opener-Policy: same-origin`,
and `X-Frame-Options: DENY` while no page may frame it. `referrer_policy`,
`resource_policy` and `opener_policy` change or drop them.

The folders of hashed files are `assets/` (Vite's) unless
`WebApp::hashed_under` names others. A route whose last part looks like a
file's name (`/pages/notes/a.md`) is the page when its first part is one
of `WebApp::client_routes(["pages"])`.

A request's path is decoded before it is looked up; one with a `.` or
`..` part, a backslash or a NUL is `404`.

## The policy

`Policy::new()` is strict and fits an app built with Vite on sokkel-ui:

```text
default-src 'self'; script-src 'self' <each inline script's hash>;
style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:;
connect-src 'self'; worker-src 'self' blob:; object-src 'none'; base-uri 'self';
form-action 'self'; frame-ancestors 'none'
```

A page runs the build's own scripts and its inline scripts by their
SHA-256 (sokkel-ui's appearance script, which runs before the page draws),
so markup that reaches a page from data the app shows runs no script. The
hashes are read from each page when it is first served (`index.html` when
the app is made, at start-up) and kept by the page's own hash, so a
rebuilt page gets its new scripts' hashes. Add what an app needs:

```rust
use sokkel_webapps::Policy;

const TILES: &str = "https://tiles.example.org https://imagery.example.org";
let policy = Policy::new().connect(TILES).image(TILES);
```

`connect`, `image`, `script`, `style`, `font`, `framed_by` and the general
`allow(directive, sources)` add sources; `without(directive)` takes one
out. A source added to a `'none'` directive replaces it. A source that
would end a directive (`;`, `,`, anything but printable ASCII) is not
added, nor those given with it, so a bad value from settings narrows the
policy rather than widens it.

## Several apps, and hosts of their own

```rust
use sokkel_webapps::{MemoryFiles, WebApp, WebApps};

let page = |text: &'static str| WebApp::new(MemoryFiles::new().with("index.html", text));
let apps = WebApps::new()
    .at("/", page("shop"))
    .at("/help", page("help"))
    .on_host("admin.example.org", "/", page("admin"));
```

A request goes to the app whose path is the longest that holds it, among
the apps of its host: those `on_host` names, when any does; otherwise
those mounted `at` a path alone. A host of its own serves only its apps,
and they are served on no other host: pages on one host share the
browser's cookies and storage, so a script injected into one app could act
with another's sign-in. A build served under a path loads its files by
relative paths (Vite's `base: './'`) and routes after `#`, or names its
path (`base: '/help/'`).

## With the session cookie and the cross-site guard

`sokkel-accounts` keeps a web app's session in an `HttpOnly` cookie
(`SessionCookie`) and guards the routes that read it against requests
another site causes (`CrossSiteGuard`). The three fit like this:

- **Put the apps inside the guard.** Mount them on the router the guard is
  layered on (`.fallback_service(apps)` before `.layer(guard)`), so its
  host list (`allowed_hosts`, `only_hosts`) covers the pages too, against
  DNS rebinding. A page is read with `GET`, which the guard lets through
  from another site; under `strict(true)` a link from another site to a
  page still opens it, and another site's `<script>` cannot load the build.
- **Resource policy.** Each file is sent with
  `Cross-Origin-Resource-Policy: same-origin`, the header the guard's
  `same_origin_resources(true)` puts on every answer; with both, they
  agree. A file other sites may embed needs `WebApp::resource_policy` and
  a guard without it.
- **Scope the cookie to the API.** `SessionCookie::path("/api")` keeps the
  cookie off page and file requests, and `SameSite=Strict` off requests
  another site starts. The policy's `connect-src 'self'` keeps a page's
  script talking to its own host, and `frame-ancestors 'none'` keeps
  another site from framing a signed-in page.
- **One app per host when apps hold different sign-ins.** The client
  header (`X-Client`) gives each app its own cookie, but a script injected
  into one page reads the same origin's storage and can send any app's
  header; a host of its own keeps an app with more power, such as an
  admin's, out of reach.

```rust
use axum::{Router, routing::get};
use sokkel_accounts::axum::CrossSiteGuard;
use sokkel_webapps::{MemoryFiles, WebApp, WebApps};

let apps = WebApps::new().at("/", WebApp::new(MemoryFiles::new().with("index.html", "app")));
let app: Router = Router::new()
    .route("/api/health", get(|| async { "ok" }))
    .fallback_service(apps)
    .layer(CrossSiteGuard::new().allowed_hosts(["app.example.org"]).same_origin_resources(true));
```

## Where the files come from

An app's build is any `Files`:

- `Embedded<E>` (the `rust-embed` feature), and `WebApp::embedded::<E>()`:
  a build compiled into the binary by rust-embed's derive. A debug build
  reads the folder at run time, so a web app rebuilt during development
  shows without building the server again; a release build compiles it in.
- `MemoryFiles`: files given in the program, for tests or a page or two.
- Your own: `fn file(&self, path: &str) -> Option<File>`.

## Examples

Runnable programs in [`examples/`](examples):

| Example | Shows |
|---|---|
| `embedded` | An API and an embedded build on one address, behind the cross-site guard; `cargo run -p sokkel-webapps --example embedded` |
| `hosts` | A shop at `/` and an admin app on a host of its own, and what a few requests get; `cargo run -p sokkel-webapps --example hosts` |

## Features and dependencies

- `axum` (default): `WebApps` is a tower `Service`, for axum's
  `Router::fallback_service`, and `WebApps::router` makes a `Router` of it.
  Brings `axum` and `tower`.
- `rust-embed` (default): `Embedded`, `WebApp::embedded`, and `rust_embed`
  re-exported for its derive.

Without features the crate depends on `http` (requests, responses,
headers) and `sha2` (the scripts' hashes and the ETags), and
`WebApps::answer` turns an `http::Request` into an `http::Response` for any
server.

## Not included

Precompressed files (`.br`, `.gz` beside each file) and compression,
which a proxy in front or a layer such as tower-http's can do; range
requests; directory listings; a nonce-based policy for pages rendered on
the server; reports of policy violations (`report-to`), which
`Policy::allow` can add.
