//! An API and a web app built into the binary, on one address.
//!
//! ```sh
//! cargo run -p sokkel-webapps --example embedded
//! curl -si http://127.0.0.1:3090/                       # the page, with its policy
//! curl -si http://127.0.0.1:3090/notes/7                # a route of the app: the same page
//! curl -si http://127.0.0.1:3090/assets/index-3f9a1c.js # a hashed file, kept a year
//! curl -si http://127.0.0.1:3090/assets/gone-000000.js  # a missing file: 404, not the page
//! curl -si http://127.0.0.1:3090/api/nope               # a missing API path: 404, not the page
//! ```
//!
//! The build is `examples/web`, compiled in by rust-embed's derive. Open
//! http://127.0.0.1:3090/ in a browser: the page runs its inline script,
//! let in by its hash, and its module script, and asks the API for its
//! health. Ctrl-C or SIGTERM stops it.

use axum::Router;
use axum::routing::get;
use sokkel_accounts::axum::CrossSiteGuard;
use sokkel_webapps::rust_embed::Embed;
use sokkel_webapps::{Policy, WebApp, WebApps};

/// The web app's build: `examples/web`, as Vite would leave it.
#[derive(Embed)]
#[folder = "examples/web"]
#[crate_path = "sokkel_webapps::rust_embed"]
struct Build;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let web = WebApp::embedded::<Build>().policy(Policy::new().image("https://tiles.example.org"));
    if let Some(policy) = web.page_policy("index.html") {
        println!("The page's Content-Security-Policy:\n  {policy}\n");
    }
    let app: Router = Router::new()
        .route("/api/health", get(|| async { "ok" }))
        .fallback_service(WebApps::new().at("/", web))
        // The guard covers the pages too: only these hosts are served.
        .layer(CrossSiteGuard::new().allowed_hosts(["127.0.0.1", "localhost"]));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:3090").await?;
    println!("Serving on http://127.0.0.1:3090/ (Ctrl-C stops it)");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
}

/// Resolves at Ctrl-C, and at SIGTERM, which a container or a service
/// manager sends to stop a program.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
