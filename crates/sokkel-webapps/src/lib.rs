//! Web apps built into the binary, and served beside the API. One artifact
//! holds the server and the apps that match it.
//!
//! A [`WebApp`] is one build (such as Vite's `dist/`) and how its files
//! are answered. [`WebApps`] says which app answers which host and path.
//!
//! - Client routes get the app's `index.html`.
//! - A missing file is `404`, never a page.
//! - Browsers keep hashed assets for a year, and check everything else
//!   again.
//! - Every page has a Content-Security-Policy ([`Policy`]) that lets in
//!   its own inline scripts by their hash.
//!
//! - [Quick start](#quick-start)
//! - [What a request gets](#what-a-request-gets)
//! - [The policy](#the-policy)
//! - [Several apps, and hosts of their own](#several-apps-and-hosts-of-their-own)
//! - [With the session cookie and the cross-site guard](#with-the-session-cookie-and-the-cross-site-guard)
//! - [Where the files come from](#where-the-files-come-from)
//! - [Features](#features)
//!
//! Runnable programs are in the crate's `examples/` directory:
//! `cargo run -p sokkel-webapps --example embedded`, and
//! `--example hosts`.
//!
//! # Quick start
//!
//! Embed the build with rust-embed's derive. It is re-exported, so you
//! need no dependency of your own. Then give the apps to the API's router
//! as its fallback:
//!
//! ```
//! use axum::{Router, routing::get};
//! use sokkel_webapps::rust_embed::Embed;
//! use sokkel_webapps::{Policy, WebApp, WebApps};
//!
//! /// The web app's build, compiled into the binary. `allow_missing`
//! /// builds the server before the web app is built; it then serves
//! /// nothing but the API.
//! #[derive(Embed)]
//! #[folder = "examples/web"]
//! #[allow_missing = true]
//! #[crate_path = "sokkel_webapps::rust_embed"]
//! struct Build;
//!
//! let web = WebApp::embedded::<Build>().policy(Policy::new().connect("https://tiles.example.org"));
//! let app: Router = Router::new()
//!     .route("/api/health", get(|| async { "ok" }))
//!     .fallback_service(WebApps::new().at("/", web));
//! # drop(app);
//! ```
//!
//! # What a request gets
//!
//! | Request | Answer |
//! |---|---|
//! | A file of the build: `/assets/index-4f2a1c.js` | The file, `Cache-Control: public, max-age=31536000, immutable` |
//! | `/`, or any other file: `/favicon.svg` | The file, `Cache-Control: no-cache` |
//! | A route of the app: `/notes/7` | `index.html`, `no-cache` |
//! | A missing file under `assets/`: `/assets/old-chunk.js` | `404` |
//! | A missing name with an extension: `/favicon.ico` | `404`, unless under one of [`WebApp::client_routes`] |
//! | Anything under `/api` that the API does not answer | `404` ([`WebApps::reserve`]) |
//! | An app's path without its slash: `/admin` | `308` to `/admin/` |
//! | Not `GET` or `HEAD` | `405` |
//!
//! Every file has these headers:
//!
//! - its `Content-Type` ([`content_type`], with a charset for text)
//! - an `ETag` (`If-None-Match` gets `304`)
//! - `X-Content-Type-Options: nosniff`
//! - `Cross-Origin-Resource-Policy: same-origin`
//!
//! A page is an HTML file, or `index.html` for a route. It also has these
//! headers:
//!
//! - its `Content-Security-Policy`
//! - `Referrer-Policy: same-origin`
//! - `Cross-Origin-Opener-Policy: same-origin`
//! - `X-Frame-Options: DENY`, while no page may frame it
//!
//! [`WebApp::referrer_policy`], [`WebApp::resource_policy`] and
//! [`WebApp::opener_policy`] change or remove them.
//!
//! ```
//! use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
//!
//! let apps = WebApps::new().at(
//!     "/",
//!     WebApp::new(
//!         MemoryFiles::new()
//!             .with("index.html", "<!doctype html><script type=\"module\" src=\"./assets/app-1a2b.js\"></script>")
//!             .with("assets/app-1a2b.js", "start()"),
//!     ),
//! );
//! let get = |path: &str| apps.answer(&http::Request::get(path).body(()).unwrap());
//!
//! let route = get("/notes/7");
//! assert_eq!(route.status(), 200);
//! assert_eq!(route.headers()["content-type"], "text/html; charset=utf-8");
//! assert_eq!(route.headers()["cache-control"], "no-cache");
//! assert!(route.headers().contains_key("content-security-policy"));
//!
//! let script = get("/assets/app-1a2b.js");
//! assert_eq!(script.headers()["cache-control"], "public, max-age=31536000, immutable");
//! assert!(!script.headers().contains_key("content-security-policy"));
//!
//! assert_eq!(get("/assets/app-0000.js").status(), 404);
//! assert_eq!(get("/favicon.ico").status(), 404);
//! assert_eq!(get("/api/notes").status(), 404);
//! ```
//!
//! # The policy
//!
//! With [`Policy::new`], a page can do these things:
//!
//! - run the build's own scripts, and its inline scripts by their SHA-256.
//!   An example is sokkel-ui's appearance script, which runs before the
//!   page draws.
//! - talk to its own host (the API and its WebSockets)
//! - load images, fonts and workers from its own host
//!
//! No page can frame it. Styles can be inline.
//!
//! The hashes are read from each page when it is first served. For
//! `index.html`, this is when the app is made, at start-up. They are kept
//! by the page's own hash. Thus a rebuilt page gets the hashes of its new
//! scripts.
//!
//! Add what an app needs, such as a map's tiles:
//!
//! ```
//! use sokkel_webapps::{MemoryFiles, Policy, WebApp, script_hash};
//!
//! const TILES: &str = "https://tiles.example.org https://imagery.example.org";
//! let app = WebApp::new(MemoryFiles::new().with("index.html", "<script>theme()</script>"))
//!     .policy(Policy::new().connect(TILES).image(TILES));
//!
//! let header = app.page_policy("index.html").unwrap();
//! assert!(header.contains(&format!("script-src 'self' {}", script_hash("theme()"))));
//! assert!(header.contains("connect-src 'self' https://tiles.example.org https://imagery.example.org"));
//! assert!(header.contains("frame-ancestors 'none'"));
//! ```
//!
//! # Several apps, and hosts of their own
//!
//! Put apps under paths of their own with [`WebApps::at`]. To isolate an
//! app, put it on a host of its own with [`WebApps::on_host`]. Pages on
//! one host share the browser's cookies and storage. Thus a script
//! injected into one app could act with the sign-in of another. A host of
//! its own serves only its apps, and no other host serves them.
//!
//! A build served under a path has two options. It can load its files by
//! relative paths (Vite's `base: './'`) and route after `#`, or it can
//! name its path (`base: '/admin/'`).
//!
//! ```
//! use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
//!
//! let page = |text: &'static str| WebApp::new(MemoryFiles::new().with("index.html", text));
//! let apps = WebApps::new()
//!     .at("/", page("shop"))
//!     .at("/help", page("help"))
//!     .on_host("admin.example.org", "/", page("admin"));
//!
//! let get = |host: &str, path: &str| {
//!     let response = apps.answer(&http::Request::get(path).header("host", host).body(()).unwrap());
//!     (response.status().as_u16(), String::from_utf8_lossy(response.body()).into_owned())
//! };
//! assert_eq!(get("example.org", "/orders/3"), (200, "shop".to_owned()));
//! assert_eq!(get("example.org", "/help/returns"), (200, "help".to_owned()));
//! assert_eq!(get("admin.example.org", "/users"), (200, "admin".to_owned()));
//! assert_eq!(get("admin.example.org", "/help/"), (200, "admin".to_owned()), "only its own app");
//! assert_eq!(get("example.org", "/help").0, 308);
//! ```
//!
//! # With the session cookie and the cross-site guard
//!
//! `sokkel-accounts` keeps a web app's session in an `HttpOnly` cookie
//! (`SessionCookie`). It guards the routes that read the cookie against
//! requests that another site causes (`CrossSiteGuard`). Use the three
//! together like this:
//!
//! - **Put the apps inside the guard.** Mount them on the router that has
//!   the guard as a layer (`.fallback_service(apps)` before
//!   `.layer(guard)`). Its host list (`allowed_hosts`, `only_hosts`) then
//!   also covers the pages, against DNS rebinding. Pages are read with
//!   `GET`, which the guard lets through from another site. Under
//!   `strict(true)`, a link from another site to a page still opens it.
//! - **Resource policy.** Each file is sent with
//!   `Cross-Origin-Resource-Policy: same-origin`. The guard's
//!   `same_origin_resources(true)` puts the same header on every answer.
//!   With both, the guard's comes last, and they agree. A file that other
//!   sites may embed needs [`WebApp::resource_policy`], and a guard
//!   without that setting.
//! - **Scope the cookie to the API.** `SessionCookie::path("/api")` keeps
//!   the cookie off page and file requests. `SameSite=Strict` keeps it off
//!   requests that another site starts. With the policy's
//!   `connect-src 'self'`, a page's script talks only to its own host.
//!   With `frame-ancestors 'none'`, another site cannot frame a signed-in
//!   page.
//! - **One app per host when apps hold different sign-ins.** The client
//!   header (`X-Client`) gives each app its own cookie. But a script
//!   injected into one page reads the storage of the same origin, and can
//!   send any app's header. Put an app with more power, such as an
//!   admin's, on a host of its own ([`WebApps::on_host`]). The script then
//!   cannot reach it.
//!
//! ```
//! use axum::{Router, routing::get};
//! use sokkel_accounts::axum::CrossSiteGuard;
//! use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
//!
//! let apps = WebApps::new().at("/", WebApp::new(MemoryFiles::new().with("index.html", "app")));
//! let app: Router = Router::new()
//!     .route("/api/health", get(|| async { "ok" }))
//!     .fallback_service(apps)
//!     .layer(CrossSiteGuard::new().allowed_hosts(["app.example.org"]).same_origin_resources(true));
//! # drop(app);
//! ```
//!
//! # Where the files come from
//!
//! An app's build is any [`Files`]:
//!
//! - [`Embedded`] (the `rust-embed` feature, and [`WebApp::embedded`]),
//!   for a build compiled into the binary
//! - [`MemoryFiles`], for files given in the program
//! - a source of your own
//!
//! In a debug build, rust-embed reads the folder at run time. Thus a web
//! app rebuilt during development shows without a new build of the server.
//! For a release build, it compiles the folder in.
//!
//! # Features
//!
//! - `axum` (default): [`WebApps`] is a tower `Service`, for axum's
//!   `Router::fallback_service`. [`WebApps::router`] makes a `Router` of
//!   it.
//! - `rust-embed` (default): [`Embedded`], [`WebApp::embedded`], and
//!   [`rust_embed`] re-exported for its derive.
//!
//! Without features, the crate needs `http` and `sha2`.
//! [`WebApps::answer`] turns an `http::Request` into an `http::Response`
//! for any server.

#![warn(missing_docs)]

#[cfg(feature = "axum")]
mod axum;
mod files;
mod policy;
mod serve;

#[cfg(feature = "rust-embed")]
pub use files::Embedded;
pub use files::{File, Files, MemoryFiles};
pub use policy::{Policy, inline_scripts, script_hash};
pub use serve::{Body, IMMUTABLE, REVALIDATE, WebApp, WebApps, content_type};

/// rust-embed, whose derive compiles a build's folder into the binary (the
/// `rust-embed` feature). Name it as the derive's `crate_path`, so that a
/// program needs no dependency of its own on it:
///
/// ```
/// use sokkel_webapps::rust_embed::Embed;
///
/// #[derive(Embed)]
/// #[folder = "examples/web"]
/// #[crate_path = "sokkel_webapps::rust_embed"]
/// struct Build;
///
/// assert!(Build::get("index.html").is_some());
/// ```
#[cfg(feature = "rust-embed")]
pub use rust_embed;
