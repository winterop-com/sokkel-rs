//! A build compiled in with rust-embed: `examples/web`, as Vite leaves a
//! build, served as it is.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use sokkel_webapps::rust_embed::Embed;
use sokkel_webapps::{Embedded, Files, IMMUTABLE, WebApp, WebApps, inline_scripts, script_hash};
use tower::ServiceExt;

#[derive(Embed)]
#[folder = "examples/web"]
#[crate_path = "sokkel_webapps::rust_embed"]
struct Build;

/// A folder that is not there: the server builds, and serves nothing.
#[derive(Embed)]
#[folder = "examples/not-built"]
#[allow_missing = true]
#[crate_path = "sokkel_webapps::rust_embed"]
struct NotBuilt;

async fn fetch(app: &Router, path: &str) -> (StatusCode, header::HeaderMap, Vec<u8>) {
    let response = app
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let body = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, body)
}

#[tokio::test]
async fn the_embedded_build_is_served() {
    let app: Router = WebApps::new().at("/", WebApp::embedded::<Build>()).router();
    let index = Build::get("index.html").unwrap().data.into_owned();

    let (status, headers, body) = fetch(&app, "/notes/7").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, index);
    // Every inline script of the build is let in by its hash, and only
    // they: a rebuild that changes one still draws.
    let page = String::from_utf8(index).unwrap();
    let scripts: Vec<&str> = inline_scripts(&page).collect();
    assert_eq!(scripts.len(), 1, "the appearance script, not the module");
    let policy = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(
        policy.contains(&format!("script-src 'self' {};", script_hash(scripts[0]))),
        "{policy}"
    );

    let (status, headers, body) = fetch(&app, "/assets/index-3f9a1c.js").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        Build::get("assets/index-3f9a1c.js")
            .unwrap()
            .data
            .into_owned()
    );
    assert_eq!(headers[header::CACHE_CONTROL], IMMUTABLE);
    assert_eq!(
        headers[header::CONTENT_TYPE],
        "text/javascript; charset=utf-8"
    );

    let (status, ..) = fetch(&app, "/assets/index-000000.js").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test]
fn the_etag_is_rust_embeds_hash() {
    let file = Embedded::<Build>::new().file("favicon.svg").unwrap();
    assert_eq!(
        file.sha256,
        Build::get("favicon.svg").unwrap().metadata.sha256_hash()
    );
    assert_eq!(file, sokkel_webapps::File::new(file.data.clone()));
}

#[tokio::test]
async fn a_build_not_there_serves_nothing() {
    let app: Router = WebApps::new()
        .at("/", WebApp::embedded::<NotBuilt>())
        .router();
    for path in ["/", "/notes/7", "/assets/index.js"] {
        assert_eq!(fetch(&app, path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
}
