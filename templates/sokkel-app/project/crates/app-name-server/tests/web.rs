//! The web app served beside the API, from a build of the test's own: the
//! page for any route, its files, its policy, and the API still the API.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use app_name_server::{AppState, app_serving, web};
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use common::Client;
use http_body_util::BodyExt;
use sokkel_webapps::{MemoryFiles, WebApp, script_hash};
use sqlx::PgPool;
use tower::ServiceExt;

const APPEARANCE: &str = "document.documentElement.dataset.appearance = 'dark'";

/// A build as Vite leaves the app's: relative paths, hashed files.
fn page() -> String {
    format!(
        "<!doctype html><html><head><script>{APPEARANCE}</script>\
         <script type=\"module\" crossorigin src=\"./assets/index-4f2a1c.js\"></script></head>\
         <body><div id=\"root\"></div></body></html>"
    )
}

fn build() -> WebApp {
    WebApp::new(
        MemoryFiles::new()
            .with("index.html", page())
            .with("assets/index-4f2a1c.js", "console.log('app')"),
    )
}

async fn get(c: &Client, path: &str) -> (StatusCode, HeaderMap, String) {
    let request = Request::get(path)
        .header(header::HOST, "127.0.0.1:8080")
        .body(Body::empty())
        .unwrap();
    let response = c.app.clone().oneshot(request).await.unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

#[sqlx::test(migrations = false)]
async fn the_web_app_is_served_beside_the_api(db: PgPool) {
    let c = Client::serving(db, web::serving(build())).await;

    let (status, headers, body) = get(&c, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, page());
    assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    // The page runs the build's scripts and its inline one by its hash,
    // talks to this host alone, and no page frames it.
    let policy = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(
        policy.contains(&format!("script-src 'self' {};", script_hash(APPEARANCE))),
        "{policy}"
    );
    assert!(policy.contains("connect-src 'self';"), "{policy}");
    assert!(policy.contains("frame-ancestors 'none'"), "{policy}");

    let (status, headers, body) = get(&c, "/assets/index-4f2a1c.js").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "console.log('app')");
    assert!(headers[header::CACHE_CONTROL].to_str().unwrap().contains("immutable"));

    // A file the build lacks is not the page, nor is a path under /api.
    for missing in ["/assets/index-000000.js", "/favicon.ico", "/api/nope"] {
        assert_eq!(get(&c, missing).await.0, StatusCode::NOT_FOUND, "{missing}");
    }
    // The API is still the API.
    let (status, headers, _) = get(&c, "/api/health").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("application/json"),
        "{headers:?}"
    );
}

#[sqlx::test(migrations = false)]
async fn the_hosts_the_server_answers_cover_the_page(db: PgPool) {
    use app_name_server::config::Server;

    app_name_server::migrate(&db).await.unwrap();
    let server = Server {
        listen: "127.0.0.1:8080".to_owned(),
        secure_cookies: false,
        allowed_hosts: vec!["app.example.org".to_owned()],
        api_reference: false,
        stop_seconds: 25,
    };
    let state = AppState::new(db.clone()).with_server(&server);
    let c = Client {
        app: app_serving(state, web::serving(build())),
        db,
    };
    // The page of a name pointed at the server's address is refused.
    assert_eq!(get(&c, "/").await.0, StatusCode::MISDIRECTED_REQUEST);
    let request = Request::get("/")
        .header(header::HOST, "app.example.org")
        .body(Body::empty())
        .unwrap();
    let response = c.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}
