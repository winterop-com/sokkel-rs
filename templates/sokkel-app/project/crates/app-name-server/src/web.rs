//! The web app (`web/apps/app`), built into the binary and served at `/`
//! beside the API, by `sokkel-webapps`.
//!
//! `bun run build` (in `web/`, or `make build`) writes the app to
//! `web/apps/app/dist`. A release build compiles those files in, so the
//! binary needs nothing beside it; a debug build reads them from the
//! folder, so a rebuilt app shows without building the server again.
//! Before the app is built the server serves the API alone, and `/` is
//! `404`.
//!
//! The app routes after `#` and loads its files by relative paths, so its
//! page is `/` and its files are under `/assets/`, kept a year (their
//! names change with their contents); the page is checked again on every
//! load. A path under `/api` the API does not answer is `404`, never the
//! page. The page carries a Content-Security-Policy that lets it run only
//! the build's scripts, its inline one (the appearance, set before it
//! draws) by its hash, talk only to this host, and be framed by no page:
//! see [`policy`].

use sokkel_webapps::rust_embed::Embed;
use sokkel_webapps::{Policy, WebApp, WebApps};

/// The web app's build, compiled in. `allow_missing`: the server builds
/// before the app is built, and serves nothing of it.
#[derive(Embed)]
#[folder = "../../web/apps/app/dist"]
#[allow_missing = true]
#[crate_path = "sokkel_webapps::rust_embed"]
struct Build;

/// The web apps the server serves: the app's build at `/`.
pub fn apps() -> WebApps {
    serving(WebApp::embedded::<Build>())
}

/// `app` at `/` with the page's [`policy`]: what [`apps`] serves the
/// build with, and tests a build of their own.
pub fn serving(app: WebApp) -> WebApps {
    WebApps::new().at("/", app.policy(policy()))
}

/// The page's Content-Security-Policy: `sokkel-webapps`' strict default.
/// A page that loads from another host (a map's tiles, say) names it
/// here: `Policy::new().connect("https://tiles.example.org")`.
pub fn policy() -> Policy {
    Policy::new()
}
