//! Web apps served through axum: what each request gets, beside an API
//! and behind the cross-site guard.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::routing::get;
use http_body_util::BodyExt;
use sokkel_accounts::axum::CrossSiteGuard;
use sokkel_webapps::{IMMUTABLE, MemoryFiles, Policy, REVALIDATE, WebApp, WebApps, script_hash};
use tower::ServiceExt;

const THEME: &str = "document.documentElement.dataset.appearance = 'dark'";

fn page(title: &str) -> String {
    format!(
        "<!doctype html><html><head><title>{title}</title>\
         <script>{THEME}</script>\
         <script type=\"module\" crossorigin src=\"./assets/index-4f2a1c.js\"></script>\
         <link rel=\"stylesheet\" href=\"./assets/index-77aa01.css\"></head>\
         <body><div id=\"root\"></div></body></html>"
    )
}

fn build(title: &str) -> MemoryFiles {
    MemoryFiles::new()
        .with("index.html", page(title))
        .with("assets/index-4f2a1c.js", format!("console.log('{title}')"))
        .with("assets/index-77aa01.css", "body { margin: 0 }")
        .with("favicon.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>")
        .with("docs/index.html", "<!doctype html><p>Docs</p>")
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Answer {
    fn header(&self, name: impl header::AsHeaderName) -> &str {
        self.headers
            .get(name)
            .map(|v| v.to_str().unwrap())
            .unwrap_or_default()
    }
}

async fn send(app: &Router, request: Request<Body>) -> Answer {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Answer {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn get_from(app: &Router, host: &str, path: &str) -> Answer {
    let request = Request::get(path)
        .header(header::HOST, host)
        .body(Body::empty())
        .unwrap();
    send(app, request).await
}

async fn fetch(app: &Router, path: &str) -> Answer {
    get_from(app, "app.example.org", path).await
}

/// One app at `/` beside an API, as a server mounts it.
fn one_app() -> Router {
    Router::new()
        .route("/api/health", get(|| async { "ok" }))
        .fallback_service(WebApps::new().at("/", WebApp::new(build("App"))))
}

#[tokio::test]
async fn client_routes_get_the_page_and_missing_files_do_not() {
    let app = one_app();
    let index = fetch(&app, "/").await;
    assert_eq!(index.status, StatusCode::OK);
    assert_eq!(index.body, page("App"));
    for route in ["/notes", "/notes/7", "/notes/7/edit", "/settings/v1.2/"] {
        let answer = fetch(&app, route).await;
        assert_eq!(answer.status, StatusCode::OK, "{route}");
        assert_eq!(answer.body, page("App"), "{route}");
        assert_eq!(answer.header(header::CACHE_CONTROL), REVALIDATE, "{route}");
    }
    for missing in [
        "/assets/index-000000.js",
        "/assets/no-extension",
        "/assets/deep/old.css",
        "/favicon.ico",
        "/robots.txt",
        "/notes/picture.png",
    ] {
        let answer = fetch(&app, missing).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{missing}");
        assert_eq!(answer.body, "", "{missing}");
        assert_eq!(answer.header(header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    }
    // The API is still the API, and what it lacks is not a page.
    assert_eq!(fetch(&app, "/api/health").await.body, "ok");
    for path in ["/api", "/api/", "/api/nope", "/api/notes/7"] {
        assert_eq!(
            fetch(&app, path).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }
    // A path that merely starts like a reserved one is the app's.
    assert_eq!(fetch(&app, "/apiary").await.status, StatusCode::OK);
    // A folder is its index.html.
    assert_eq!(
        fetch(&app, "/docs/").await.body,
        "<!doctype html><p>Docs</p>"
    );
}

#[tokio::test]
async fn client_routes_may_look_like_files() {
    let app: Router = WebApps::new()
        .at(
            "/",
            WebApp::new(build("App")).client_routes(["page", "/files/"]),
        )
        .router();
    for route in ["/page/notes/a.md", "/files/report.v2.pdf"] {
        assert_eq!(fetch(&app, route).await.body, page("App"), "{route}");
    }
    assert_eq!(
        fetch(&app, "/other/a.md").await.status,
        StatusCode::NOT_FOUND
    );
    // Under the hashed folder a file is a file, whatever the routes say.
    let app: Router = WebApps::new()
        .at("/", WebApp::new(build("App")).client_routes(["assets"]))
        .router();
    assert_eq!(
        fetch(&app, "/assets/gone.js").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn files_have_their_type_cache_and_headers() {
    let app = one_app();
    let script = fetch(&app, "/assets/index-4f2a1c.js").await;
    assert_eq!(script.status, StatusCode::OK);
    assert_eq!(script.body, "console.log('App')");
    assert_eq!(
        script.header(header::CONTENT_TYPE),
        "text/javascript; charset=utf-8"
    );
    assert_eq!(script.header(header::CACHE_CONTROL), IMMUTABLE);
    assert_eq!(script.header(header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert_eq!(script.header("cross-origin-resource-policy"), "same-origin");
    // A file is no page, and carries none of a page's headers.
    for name in [
        "content-security-policy",
        "referrer-policy",
        "x-frame-options",
        "cross-origin-opener-policy",
    ] {
        assert!(!script.headers.contains_key(name), "{name}");
    }

    let style = fetch(&app, "/assets/index-77aa01.css").await;
    assert_eq!(
        style.header(header::CONTENT_TYPE),
        "text/css; charset=utf-8"
    );
    let icon = fetch(&app, "/favicon.svg").await;
    assert_eq!(icon.header(header::CONTENT_TYPE), "image/svg+xml");
    assert_eq!(icon.header(header::CACHE_CONTROL), REVALIDATE);

    let index = fetch(&app, "/").await;
    assert_eq!(
        index.header(header::CONTENT_TYPE),
        "text/html; charset=utf-8"
    );
    assert_eq!(index.header(header::CACHE_CONTROL), "no-cache");
    assert_eq!(index.header(header::X_CONTENT_TYPE_OPTIONS), "nosniff");
    assert_eq!(index.header(header::REFERRER_POLICY), "same-origin");
    assert_eq!(index.header(header::X_FRAME_OPTIONS), "DENY");
    assert_eq!(index.header("cross-origin-opener-policy"), "same-origin");
    assert_eq!(index.header("cross-origin-resource-policy"), "same-origin");
}

#[tokio::test]
async fn an_unchanged_file_is_not_sent_again() {
    let app = one_app();
    let first = fetch(&app, "/notes/7").await;
    let etag = first.header(header::ETAG).to_owned();
    assert!(etag.starts_with('"') && etag.len() == 34, "{etag}");
    // A route and `/` are the same page, with the same tag.
    assert_eq!(fetch(&app, "/").await.header(header::ETAG), etag);
    for sent in [
        etag.clone(),
        format!("W/{etag}"),
        format!("\"other\", {etag}"),
        "*".to_owned(),
    ] {
        let request = Request::get("/")
            .header(header::IF_NONE_MATCH, &sent)
            .body(Body::empty())
            .unwrap();
        let answer = send(&app, request).await;
        assert_eq!(answer.status, StatusCode::NOT_MODIFIED, "{sent}");
        assert_eq!(answer.body, "");
        assert_eq!(answer.header(header::ETAG), etag);
    }
    let request = Request::get("/")
        .header(header::IF_NONE_MATCH, "\"stale\"")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, request).await.status, StatusCode::OK);
}

#[tokio::test]
async fn only_get_and_head_are_answered() {
    let app = one_app();
    let head = send(&app, Request::head("/").body(Body::empty()).unwrap()).await;
    assert_eq!(head.status, StatusCode::OK);
    assert_eq!(head.body, "", "a server sends no body for HEAD");
    assert_eq!(
        head.header(header::CONTENT_LENGTH),
        page("App").len().to_string()
    );
    assert_eq!(
        head.header(header::CONTENT_TYPE),
        "text/html; charset=utf-8"
    );
    for method in [Method::POST, Method::PUT, Method::DELETE] {
        let answer = send(
            &app,
            Request::builder()
                .method(method.clone())
                .uri("/notes")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
        assert_eq!(answer.header(header::ALLOW), "GET, HEAD");
    }
}

#[tokio::test]
async fn paths_out_of_the_build_are_refused() {
    let app = one_app();
    for path in [
        "/../Cargo.toml",
        "/assets/%2e%2e/%2e%2e/Cargo.toml",
        "/notes/./7",
        "/a%5c..%5cCargo.toml",
        "/a%00b",
        "/%ff",
    ] {
        let answer = fetch(&app, path).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
    }
    // An encoded name is decoded before it is looked up.
    let app: Router = WebApps::new()
        .at(
            "/",
            WebApp::new(MemoryFiles::new().with("a file.txt", "spaced")),
        )
        .router();
    assert_eq!(fetch(&app, "/a%20file.txt").await.body, "spaced");
}

#[tokio::test]
async fn the_page_runs_only_its_own_scripts() {
    let tiles = "https://tiles.example.org https://imagery.example.org";
    let app: Router = WebApps::new()
        .at(
            "/",
            WebApp::new(build("App")).policy(Policy::new().connect(tiles).image(tiles)),
        )
        .router();
    let page = fetch(&app, "/notes/7").await;
    let policy = page.header(header::CONTENT_SECURITY_POLICY);
    let directive = |name: &str| {
        policy
            .split(';')
            .map(str::trim)
            .find(|d| d.split(' ').next() == Some(name))
            .unwrap_or_else(|| panic!("no {name} in {policy}"))
            .to_owned()
    };
    // The inline script by its hash, the build's files by 'self', nothing
    // inline or evaluated otherwise.
    assert_eq!(
        directive("script-src"),
        format!("script-src 'self' {}", script_hash(THEME))
    );
    assert!(!policy.contains("unsafe-eval"), "{policy}");
    assert_eq!(
        directive("connect-src"),
        "connect-src 'self' https://tiles.example.org https://imagery.example.org"
    );
    assert_eq!(
        directive("img-src"),
        "img-src 'self' data: blob: https://tiles.example.org https://imagery.example.org"
    );
    assert_eq!(directive("frame-ancestors"), "frame-ancestors 'none'");
    assert_eq!(directive("object-src"), "object-src 'none'");
    // The hash is the browser's: SHA-256 of the script's text, base64.
    assert_eq!(
        script_hash("alert(1)"),
        "'sha256-bhHHL3z2vDgxUt0W3dWQOrprscmda2Y5pLsLg4GF+pI='"
    );
}

#[tokio::test]
async fn a_rebuilt_page_gets_its_new_scripts_hashes() {
    struct Changing(std::sync::atomic::AtomicUsize);
    impl sokkel_webapps::Files for Changing {
        fn file(&self, path: &str) -> Option<sokkel_webapps::File> {
            let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) / 2;
            (path == "index.html").then(|| {
                sokkel_webapps::File::new(format!("<script>build({n})</script>").into_bytes())
            })
        }
    }
    let app: Router = WebApps::new()
        .at("/", WebApp::new(Changing(0.into())))
        .router();
    let mut seen = Vec::new();
    for _ in 0..3 {
        let page = fetch(&app, "/").await;
        let script = page
            .body
            .trim_start_matches("<script>")
            .trim_end_matches("</script>")
            .to_owned();
        assert!(
            page.header(header::CONTENT_SECURITY_POLICY)
                .contains(&script_hash(&script)),
            "{script}"
        );
        seen.push(script);
    }
    seen.dedup();
    assert!(seen.len() > 1, "the build changed: {seen:?}");
}

#[tokio::test]
async fn a_page_may_be_framed_when_its_policy_says_so() {
    let app: Router = WebApps::new()
        .at(
            "/",
            WebApp::new(build("App"))
                .policy(Policy::new().framed_by("'self'"))
                .referrer_policy(None)
                .opener_policy(None)
                .resource_policy(Some(axum::http::HeaderValue::from_static("cross-origin"))),
        )
        .router();
    let page = fetch(&app, "/").await;
    assert!(
        page.header(header::CONTENT_SECURITY_POLICY)
            .ends_with("frame-ancestors 'self'")
    );
    assert!(!page.headers.contains_key(header::X_FRAME_OPTIONS));
    assert!(!page.headers.contains_key(header::REFERRER_POLICY));
    assert!(!page.headers.contains_key("cross-origin-opener-policy"));
    assert_eq!(page.header("cross-origin-resource-policy"), "cross-origin");
}

/// A shop at `/`, its help at `/help/`, and an admin app on a host of its
/// own.
fn three_apps() -> Router {
    WebApps::new()
        .at("/", WebApp::new(build("Shop")))
        .at("/help", WebApp::new(build("Help")))
        .on_host("Admin.Example.org", "/", WebApp::new(build("Admin")))
        .router()
}

#[tokio::test]
async fn several_apps_each_under_its_path() {
    let app = three_apps();
    let shop = "shop.example.org";
    assert_eq!(get_from(&app, shop, "/orders/3").await.body, page("Shop"));
    assert_eq!(get_from(&app, shop, "/help/").await.body, page("Help"));
    assert_eq!(
        get_from(&app, shop, "/help/returns/7").await.body,
        page("Help")
    );
    // Each app's files under its own path.
    assert_eq!(
        get_from(&app, shop, "/assets/index-4f2a1c.js").await.body,
        "console.log('Shop')"
    );
    assert_eq!(
        get_from(&app, shop, "/help/assets/index-4f2a1c.js")
            .await
            .body,
        "console.log('Help')"
    );
    // A path that only starts like an app's is the shop's.
    assert_eq!(get_from(&app, shop, "/helpers").await.body, page("Shop"));
    // An app's path without its slash goes there, keeping the query.
    let bare = get_from(&app, shop, "/help?topic=returns").await;
    assert_eq!(bare.status, StatusCode::PERMANENT_REDIRECT);
    assert_eq!(bare.header(header::LOCATION), "/help/?topic=returns");
}

#[tokio::test]
async fn an_app_on_a_host_of_its_own_is_served_only_there() {
    let app = three_apps();
    for host in ["admin.example.org", "ADMIN.example.org:8443"] {
        assert_eq!(
            get_from(&app, host, "/users/7").await.body,
            page("Admin"),
            "{host}"
        );
        assert_eq!(
            get_from(&app, host, "/assets/index-4f2a1c.js").await.body,
            "console.log('Admin')"
        );
        // The host serves its own app alone: no shop, no help.
        assert_eq!(get_from(&app, host, "/help/").await.body, page("Admin"));
        assert_eq!(get_from(&app, host, "/help").await.status, StatusCode::OK);
        assert_eq!(
            get_from(&app, host, "/api/users").await.status,
            StatusCode::NOT_FOUND
        );
    }
    for host in ["shop.example.org", "127.0.0.1:8080", "[::1]:8080"] {
        assert_eq!(get_from(&app, host, "/").await.body, page("Shop"), "{host}");
    }
    // A request with no host is served by the apps no host claims.
    let request = Request::get("/").body(Body::empty()).unwrap();
    assert_eq!(send(&app, request).await.body, page("Shop"));
}

#[tokio::test]
async fn what_no_app_answers_is_not_found() {
    let app: Router = WebApps::new()
        .at("/admin", WebApp::new(build("Admin")))
        .reserve("/metrics/")
        .router();
    assert_eq!(fetch(&app, "/").await.status, StatusCode::NOT_FOUND);
    assert_eq!(fetch(&app, "/other").await.status, StatusCode::NOT_FOUND);
    assert_eq!(fetch(&app, "/admin/x").await.body, page("Admin"));
    let app: Router = WebApps::new()
        .reserve("/metrics")
        .at("/", WebApp::new(build("App")))
        .router();
    assert_eq!(
        fetch(&app, "/metrics/x").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(fetch(&app, "/api/x").await.status, StatusCode::NOT_FOUND);
    let app: Router = WebApps::new()
        .unreserved()
        .at("/", WebApp::new(build("App")))
        .router();
    assert_eq!(fetch(&app, "/api/x").await.body, page("App"));
    // An app with no index.html has no page to fall back on.
    let app: Router = WebApps::new()
        .at("/", WebApp::new(MemoryFiles::new().with("a.txt", "a")))
        .router();
    assert_eq!(fetch(&app, "/").await.status, StatusCode::NOT_FOUND);
    assert_eq!(fetch(&app, "/route").await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn behind_the_cross_site_guard() {
    let app: Router = Router::new()
        .route("/api/health", get(|| async { "ok" }))
        .fallback_service(WebApps::new().at("/", WebApp::new(build("App"))))
        .layer(
            CrossSiteGuard::new()
                .allowed_hosts(["app.example.org"])
                .same_origin_resources(true)
                .strict(true),
        );
    // The guard's host list covers the pages.
    assert_eq!(
        get_from(&app, "rebound.example.net", "/").await.status,
        StatusCode::MISDIRECTED_REQUEST
    );
    // A link from another site opens a page, even under strict.
    let request = Request::get("/notes/7")
        .header(header::HOST, "app.example.org")
        .header("sec-fetch-site", "cross-site")
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .body(Body::empty())
        .unwrap();
    let opened = send(&app, request).await;
    assert_eq!(opened.status, StatusCode::OK);
    assert_eq!(opened.body, page("App"));
    // Another site's <script> cannot load the build under strict, and the
    // resource policy the guard and the app send agree.
    let request = Request::get("/assets/index-4f2a1c.js")
        .header(header::HOST, "app.example.org")
        .header("sec-fetch-site", "cross-site")
        .header("sec-fetch-mode", "no-cors")
        .header("sec-fetch-dest", "script")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, request).await.status, StatusCode::FORBIDDEN);
    let own = fetch(&app, "/assets/index-4f2a1c.js").await;
    assert_eq!(own.status, StatusCode::OK);
    assert_eq!(
        own.headers
            .get_all("cross-origin-resource-policy")
            .iter()
            .collect::<Vec<_>>(),
        ["same-origin"]
    );
}
