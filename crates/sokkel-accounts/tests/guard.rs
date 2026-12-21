//! The cross-site guard and the session cookie on a router: what a page
//! on another site may make a browser send, and what it may not.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use http_body_util::BodyExt;
use sokkel_accounts::SessionToken;
use sokkel_accounts::axum::{Authenticator, CrossSiteGuard, SameSite, SessionCookie, SignedIn};
use sokkel_problems::Problem;
use tower::ServiceExt;

/// Knows the token `good`, kept in a cookie per client.
#[derive(Clone)]
struct OneToken {
    cookie: SessionCookie,
}

impl Authenticator for OneToken {
    type Account = &'static str;

    async fn authenticate(&self, token: &str) -> Result<Option<&'static str>, Problem> {
        Ok((token == "good").then_some("ada"))
    }

    fn session_cookie(&self) -> Option<&SessionCookie> {
        Some(&self.cookie)
    }
}

async fn whoami(signed_in: SignedIn<&'static str>) -> &'static str {
    signed_in.account
}

/// Opens the session `good`: in the client's cookie, or in the answer.
async fn sign_in(State(state): State<OneToken>, headers: HeaderMap) -> impl IntoResponse {
    let (cookie, token) = state.cookie.hand_over(&headers, SessionToken::from("good"));
    (
        cookie,
        token.map(SessionToken::into_string).unwrap_or_default(),
    )
}

async fn sign_out(State(state): State<OneToken>, headers: HeaderMap) -> impl IntoResponse {
    (state.cookie.clear(&headers), StatusCode::NO_CONTENT)
}

/// An answer granting another site credentials, as a permissive CORS
/// layer would.
async fn permissive() -> impl IntoResponse {
    (
        [
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "https://evil.example"),
            (header::ACCESS_CONTROL_ALLOW_CREDENTIALS, "true"),
        ],
        "secrets",
    )
}

fn app(guard: CrossSiteGuard) -> Router {
    let cookie = SessionCookie::new("app")
        .path("/api")
        .same_site(SameSite::Strict);
    let api = Router::new()
        .route("/whoami", get(whoami).post(whoami))
        .route("/sign-in", post(sign_in))
        .route("/sign-out", post(sign_out))
        .route("/permissive", get(permissive))
        .route("/live", get(|| async { "upgraded" }))
        .with_state(OneToken { cookie })
        .layer(guard);
    Router::new().nest("/api", api)
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

async fn send(app: Router, method: Method, path: &str, headers: &[(&str, &str)]) -> Answer {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = app
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Answer {
        status,
        headers,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

fn code(answer: &Answer) -> String {
    let problem: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
    problem["code"].as_str().unwrap().to_owned()
}

const HOST: (&str, &str) = ("host", "app.example");
const SESSION: (&str, &str) = ("cookie", "app_web=good");
const CLIENT: (&str, &str) = ("x-client", "web");

#[tokio::test]
async fn a_write_from_another_site_with_the_cookie_is_refused() {
    for from in [
        [("sec-fetch-site", "cross-site"), HOST],
        [("sec-fetch-site", "same-site"), HOST],
        [("origin", "https://evil.example"), HOST],
    ] {
        let mut headers = vec![SESSION, CLIENT];
        headers.extend(from);
        let answer = send(
            app(CrossSiteGuard::new()),
            Method::POST,
            "/api/whoami",
            &headers,
        )
        .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{from:?}");
        assert_eq!(code(&answer), "cross_site");
        assert_eq!(
            answer.headers[header::CONTENT_TYPE],
            "application/problem+json"
        );
    }
}

#[tokio::test]
async fn a_write_from_this_site_or_no_browser_passes() {
    for from in [
        vec![("sec-fetch-site", "same-origin"), HOST],
        vec![("sec-fetch-site", "none"), HOST],
        vec![("origin", "https://app.example"), HOST],
        vec![("origin", "http://app.example"), HOST],
        vec![HOST],
        vec![],
    ] {
        let mut headers = vec![SESSION, CLIENT];
        headers.extend(from.iter().copied());
        let answer = send(
            app(CrossSiteGuard::new()),
            Method::POST,
            "/api/whoami",
            &headers,
        )
        .await;
        assert_eq!(
            (answer.status, answer.body.as_str()),
            (StatusCode::OK, "ada"),
            "{from:?}"
        );
    }
}

#[tokio::test]
async fn a_bearer_token_is_not_guarded() {
    let answer = send(
        app(CrossSiteGuard::new()),
        Method::POST,
        "/api/whoami",
        &[
            ("authorization", "Bearer good"),
            ("sec-fetch-site", "cross-site"),
        ],
    )
    .await;
    assert_eq!(
        (answer.status, answer.body.as_str()),
        (StatusCode::OK, "ada")
    );
}

#[tokio::test]
async fn signing_in_from_another_site_is_refused() {
    let answer = send(
        app(CrossSiteGuard::new()),
        Method::POST,
        "/api/sign-in",
        &[CLIENT, ("sec-fetch-site", "cross-site")],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert!(!answer.headers.contains_key(header::SET_COOKIE));
}

#[tokio::test]
async fn a_read_from_another_site_passes_unless_strict() {
    let headers = [SESSION, CLIENT, ("sec-fetch-site", "cross-site")];
    let answer = send(
        app(CrossSiteGuard::new()),
        Method::GET,
        "/api/whoami",
        &headers,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);

    let strict = CrossSiteGuard::new().strict(true);
    let answer = send(app(strict.clone()), Method::GET, "/api/whoami", &headers).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    let bearer = [
        ("authorization", "Bearer good"),
        ("sec-fetch-site", "cross-site"),
    ];
    let answer = send(app(strict), Method::GET, "/api/whoami", &bearer).await;
    assert_eq!(
        answer.status,
        StatusCode::FORBIDDEN,
        "strict refuses bearer tokens too"
    );
}

/// A link from another site to a page, as a browser sends it.
const LINK_FOLLOWED: [(&str, &str); 3] = [
    ("sec-fetch-site", "cross-site"),
    ("sec-fetch-mode", "navigate"),
    ("sec-fetch-dest", "document"),
];

#[tokio::test]
async fn strict_lets_a_link_from_another_site_open_a_page() {
    let strict = CrossSiteGuard::new().strict(true);
    for method in [Method::GET, Method::HEAD] {
        let mut headers = vec![SESSION, CLIENT];
        headers.extend(LINK_FOLLOWED);
        let answer = send(app(strict.clone()), method.clone(), "/api/whoami", &headers).await;
        assert_eq!(answer.status, StatusCode::OK, "{method}");
    }
    let mut sibling = LINK_FOLLOWED.to_vec();
    sibling[0] = ("sec-fetch-site", "same-site");
    let answer = send(app(strict), Method::GET, "/api/whoami", &sibling).await;
    assert_eq!(
        answer.status,
        StatusCode::UNAUTHORIZED,
        "through, no session"
    );
}

#[tokio::test]
async fn strict_still_refuses_what_another_site_can_read_or_frame() {
    let elsewhere = ("sec-fetch-site", "cross-site");
    for (method, mode, dest) in [
        (Method::GET, "cors", "empty"),
        (Method::GET, "no-cors", "image"),
        (Method::GET, "no-cors", "script"),
        (Method::GET, "navigate", "iframe"),
        (Method::GET, "navigate", "frame"),
        (Method::GET, "navigate", "object"),
        (Method::GET, "navigate", "embed"),
        (Method::GET, "cors", "document"),
        (Method::POST, "navigate", "document"),
    ] {
        let headers = [
            elsewhere,
            ("sec-fetch-mode", mode),
            ("sec-fetch-dest", dest),
        ];
        let answer = send(
            app(CrossSiteGuard::new().strict(true)),
            method.clone(),
            "/api/whoami",
            &headers,
        )
        .await;
        assert_eq!(
            answer.status,
            StatusCode::FORBIDDEN,
            "{method} {mode} {dest}"
        );
    }
    for half in [
        [elsewhere, ("sec-fetch-mode", "navigate")],
        [elsewhere, ("sec-fetch-dest", "document")],
    ] {
        let answer = send(
            app(CrossSiteGuard::new().strict(true)),
            Method::GET,
            "/api/whoami",
            &half,
        )
        .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{half:?}");
    }
}

#[tokio::test]
async fn a_strict_guard_on_the_api_alone_leaves_the_pages_open() {
    let guard = CrossSiteGuard::new();
    let api = Router::new()
        .route("/data", get(|| async { "data" }))
        .layer(guard.clone().strict(true));
    let site = Router::new()
        .route("/logo.svg", get(|| async { "logo" }))
        .nest("/api", api)
        .layer(guard);
    let image = [
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-mode", "no-cors"),
        ("sec-fetch-dest", "image"),
    ];
    let logo = send(site.clone(), Method::GET, "/logo.svg", &image).await;
    assert_eq!(logo.status, StatusCode::OK);
    let data = send(site, Method::GET, "/api/data", &image).await;
    assert_eq!(data.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_cookie_counts_only_with_the_client_header() {
    let answer = send(
        app(CrossSiteGuard::new()),
        Method::GET,
        "/api/whoami",
        &[SESSION, ("sec-fetch-site", "same-origin")],
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn signing_in_with_the_client_header_sets_the_cookie_and_sends_no_token() {
    let answer = send(
        app(CrossSiteGuard::new()),
        Method::POST,
        "/api/sign-in",
        &[CLIENT, ("origin", "https://app.example"), HOST],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body, "");
    assert_eq!(
        answer.headers[header::SET_COOKIE],
        "app_web=good; Path=/api; Max-Age=34560000; HttpOnly; SameSite=Strict; Secure"
    );

    let answer = send(
        app(CrossSiteGuard::new()),
        Method::POST,
        "/api/sign-in",
        &[],
    )
    .await;
    assert_eq!(answer.body, "good", "no client, so the token in the answer");
    assert!(!answer.headers.contains_key(header::SET_COOKIE));

    let answer = send(
        app(CrossSiteGuard::new()),
        Method::POST,
        "/api/sign-out",
        &[CLIENT],
    )
    .await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    assert_eq!(
        answer.headers[header::SET_COOKIE],
        "app_web=; Path=/api; Max-Age=0; HttpOnly; SameSite=Strict"
    );
}

#[tokio::test]
async fn a_preflight_from_another_site_is_refused() {
    let answer = send(
        app(CrossSiteGuard::new()),
        Method::OPTIONS,
        "/api/whoami",
        &[
            ("origin", "https://evil.example"),
            ("access-control-request-method", "GET"),
            ("access-control-request-headers", "x-client"),
            ("sec-fetch-site", "cross-site"),
        ],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_answer_granting_another_site_credentials_is_refused() {
    let elsewhere = [("sec-fetch-site", "cross-site")];
    let answer = send(
        app(CrossSiteGuard::new()),
        Method::GET,
        "/api/permissive",
        &elsewhere,
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert!(!answer.body.contains("secrets"));

    let here = [("sec-fetch-site", "same-origin")];
    let answer = send(
        app(CrossSiteGuard::new()),
        Method::GET,
        "/api/permissive",
        &here,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
}

#[tokio::test]
async fn a_websocket_handshake_opens_only_from_its_own_host() {
    let upgrade = [("upgrade", "websocket"), ("connection", "upgrade"), HOST];
    let with = |origin: &'static str| {
        let mut headers = upgrade.to_vec();
        headers.push(("origin", origin));
        headers
    };
    let own = send(
        app(CrossSiteGuard::new()),
        Method::GET,
        "/api/live",
        &with("https://app.example"),
    )
    .await;
    assert_eq!(own.status, StatusCode::OK);
    let sibling = send(
        app(CrossSiteGuard::new()),
        Method::GET,
        "/api/live",
        &with("https://ops.app.example"),
    )
    .await;
    assert_eq!(sibling.status, StatusCode::FORBIDDEN);
    let mut rewritten = with("https://app.example");
    rewritten.push(("sec-fetch-site", "same-origin"));
    rewritten.retain(|(name, _)| *name != "host");
    rewritten.push(("host", "127.0.0.1:8080"));
    let behind_a_rewriting_proxy = send(
        app(CrossSiteGuard::new()),
        Method::GET,
        "/api/live",
        &rewritten,
    )
    .await;
    assert_eq!(behind_a_rewriting_proxy.status, StatusCode::FORBIDDEN);

    let off = CrossSiteGuard::new().websockets(false);
    let sibling = send(
        app(off),
        Method::GET,
        "/api/live",
        &with("https://ops.app.example"),
    )
    .await;
    assert_eq!(sibling.status, StatusCode::OK);
}

#[tokio::test]
async fn an_unknown_host_is_misdirected() {
    let guard = CrossSiteGuard::new().allowed_hosts(["localhost", "127.0.0.1:8080"]);
    for (host, status) in [
        ("localhost", StatusCode::OK),
        ("localhost:5173", StatusCode::OK),
        ("127.0.0.1:8080", StatusCode::OK),
        ("127.0.0.1:9090", StatusCode::MISDIRECTED_REQUEST),
        ("rebound.evil.example", StatusCode::MISDIRECTED_REQUEST),
    ] {
        let answer = send(
            app(guard.clone()),
            Method::GET,
            "/api/whoami",
            &[("host", host), ("authorization", "Bearer good")],
        )
        .await;
        assert_eq!(answer.status, status, "{host}");
        if status == StatusCode::MISDIRECTED_REQUEST {
            assert_eq!(code(&answer), "unknown_host");
        }
    }
    let answer = send(app(guard), Method::GET, "/api/whoami", &[]).await;
    assert_eq!(
        answer.status,
        StatusCode::MISDIRECTED_REQUEST,
        "no host at all"
    );
}

#[tokio::test]
async fn an_empty_host_list_serves_any_host_and_an_empty_only_list_none() {
    let bearer = ("authorization", "Bearer good");
    let any = CrossSiteGuard::new().allowed_hosts(Vec::<String>::new());
    let answer = send(app(any), Method::GET, "/api/whoami", &[HOST, bearer]).await;
    assert_eq!(
        answer.status,
        StatusCode::OK,
        "allowed_hosts([]) serves any"
    );

    let none = CrossSiteGuard::new().only_hosts(Vec::<String>::new());
    for headers in [
        vec![HOST, bearer],
        vec![("host", "localhost"), bearer],
        vec![bearer],
    ] {
        let answer = send(app(none.clone()), Method::GET, "/api/whoami", &headers).await;
        assert_eq!(
            answer.status,
            StatusCode::MISDIRECTED_REQUEST,
            "{headers:?}"
        );
        assert_eq!(code(&answer), "unknown_host");
    }

    let named = CrossSiteGuard::new().only_hosts(["App.example"]);
    let answer = send(
        app(named.clone()),
        Method::GET,
        "/api/whoami",
        &[HOST, bearer],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "a name in any case");
    let answer = send(
        app(named.clone()),
        Method::GET,
        "/api/whoami",
        &[("host", "localhost"), bearer],
    )
    .await;
    assert_eq!(answer.status, StatusCode::MISDIRECTED_REQUEST);

    let reopened = named.allowed_hosts(Vec::<String>::new());
    let answer = send(
        app(reopened),
        Method::GET,
        "/api/whoami",
        &[("host", "localhost"), bearer],
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "the last setting wins");
}

#[tokio::test]
async fn resources_are_kept_to_this_origin_when_asked() {
    let answer = send(app(CrossSiteGuard::new()), Method::GET, "/api/whoami", &[]).await;
    assert!(!answer.headers.contains_key("cross-origin-resource-policy"));
    let corp = CrossSiteGuard::new().same_origin_resources(true);
    for path in ["/api/whoami", "/api/permissive"] {
        let answer = send(app(corp.clone()), Method::GET, path, &[]).await;
        assert_eq!(
            answer.headers["cross-origin-resource-policy"], "same-origin",
            "{path}"
        );
    }
    let refused = send(
        app(corp),
        Method::POST,
        "/api/whoami",
        &[("sec-fetch-site", "cross-site")],
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(
        refused.headers["cross-origin-resource-policy"],
        "same-origin"
    );
}

/// A guard that counts the server's own app on another site as its own.
fn with_own_app() -> CrossSiteGuard {
    CrossSiteGuard::new()
        .allowed_origins(["https://app.example.com", "http://localhost:5173"])
        .unwrap()
}

/// A signed-out page's request, with neither a cookie nor a bearer token.
fn signed_out(origin: &'static str, site: &'static str) -> Vec<(&'static str, &'static str)> {
    vec![HOST, ("origin", origin), ("sec-fetch-site", site)]
}

#[tokio::test]
async fn a_write_from_an_allowed_origin_passes() {
    for (origin, site) in [
        ("https://app.example.com", "cross-site"),
        ("https://app.example.com", "same-site"),
        ("http://localhost:5173", "cross-site"),
    ] {
        let answer = send(
            app(with_own_app()),
            Method::POST,
            "/api/sign-in",
            &signed_out(origin, site),
        )
        .await;
        assert_eq!(
            (answer.status, answer.body.as_str()),
            (StatusCode::OK, "good"),
            "{origin} {site}"
        );
    }
    let without_fetch_metadata = send(
        app(with_own_app()),
        Method::POST,
        "/api/whoami",
        &[HOST, SESSION, CLIENT, ("origin", "https://app.example.com")],
    )
    .await;
    assert_eq!(without_fetch_metadata.status, StatusCode::OK);
    let preflight = send(
        app(with_own_app()),
        Method::OPTIONS,
        "/api/sign-in",
        &[
            HOST,
            ("origin", "https://app.example.com"),
            ("sec-fetch-site", "cross-site"),
            ("access-control-request-method", "POST"),
        ],
    )
    .await;
    assert_ne!(preflight.status, StatusCode::FORBIDDEN, "a preflight too");
}

#[tokio::test]
async fn a_write_from_an_origin_not_listed_is_still_refused() {
    for guard in [CrossSiteGuard::new(), with_own_app()] {
        let answer = send(
            app(guard),
            Method::POST,
            "/api/sign-in",
            &signed_out("https://evil.example", "cross-site"),
        )
        .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
        assert_eq!(code(&answer), "cross_site");
    }
    let default = send(
        app(CrossSiteGuard::new()),
        Method::POST,
        "/api/sign-in",
        &signed_out("https://app.example.com", "cross-site"),
    )
    .await;
    assert_eq!(default.status, StatusCode::FORBIDDEN, "none by default");
    let cleared = with_own_app()
        .allowed_origins(Vec::<String>::new())
        .unwrap();
    let answer = send(
        app(cleared),
        Method::POST,
        "/api/sign-in",
        &signed_out("https://app.example.com", "cross-site"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN, "the last list wins");
}

#[tokio::test]
async fn an_allowed_origin_matches_in_any_case_and_with_its_default_port() {
    let written = CrossSiteGuard::new()
        .allowed_origins(["HTTPS://App.Example.com:443", "http://Localhost:80"])
        .unwrap();
    for origin in [
        "https://app.example.com",
        "https://APP.example.com",
        "https://app.example.com:443",
        "http://localhost",
    ] {
        let answer = send(
            app(written.clone()),
            Method::POST,
            "/api/sign-in",
            &signed_out(origin, "cross-site"),
        )
        .await;
        assert_eq!(answer.status, StatusCode::OK, "{origin}");
    }
}

#[tokio::test]
async fn a_lookalike_of_an_allowed_origin_is_refused() {
    for origin in [
        "http://app.example.com",
        "https://app.example.com:8443",
        "https://www.app.example.com",
        "https://example.com",
        "https://app.example.com.evil.example",
        "https://evilapp.example.com",
        "http://localhost:5174",
        "https://localhost:5173",
        "http://localhost",
        "null",
        "https://app.example.com/",
    ] {
        let answer = send(
            app(with_own_app()),
            Method::POST,
            "/api/sign-in",
            &signed_out(origin, "cross-site"),
        )
        .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{origin}");
    }
}

#[tokio::test]
async fn a_referer_without_an_origin_is_not_matched() {
    let answer = send(
        app(with_own_app()),
        Method::POST,
        "/api/sign-in",
        &[
            HOST,
            ("referer", "https://app.example.com/start"),
            ("sec-fetch-site", "cross-site"),
        ],
    )
    .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_websocket_handshake_opens_from_an_allowed_origin() {
    let handshake = |origin: &'static str| {
        vec![
            ("upgrade", "websocket"),
            ("connection", "upgrade"),
            HOST,
            ("origin", origin),
            ("sec-fetch-site", "cross-site"),
        ]
    };
    for (origin, status) in [
        ("https://app.example.com", StatusCode::OK),
        ("https://APP.example.com:443", StatusCode::OK),
        ("https://www.app.example.com", StatusCode::FORBIDDEN),
        ("http://app.example.com", StatusCode::FORBIDDEN),
        ("https://evil.example", StatusCode::FORBIDDEN),
    ] {
        let answer = send(
            app(with_own_app()),
            Method::GET,
            "/api/live",
            &handshake(origin),
        )
        .await;
        assert_eq!(answer.status, status, "{origin}");
    }
    let default = send(
        app(CrossSiteGuard::new()),
        Method::GET,
        "/api/live",
        &handshake("https://app.example.com"),
    )
    .await;
    assert_eq!(default.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_allowed_origin_does_not_open_a_host_not_served() {
    let guard = with_own_app().only_hosts(["api.example.com"]);
    let answer = send(
        app(guard),
        Method::POST,
        "/api/sign-in",
        &signed_out("https://app.example.com", "cross-site"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::MISDIRECTED_REQUEST);
}

#[test]
fn an_entry_that_is_not_an_origin_is_refused_by_name() {
    for entry in [
        "app.example.com",
        "https://app.example.com/",
        "https://*.example.com",
        "ftp://app.example.com",
        "null",
        "https://app.example.com:99999",
    ] {
        let bad = CrossSiteGuard::new()
            .allowed_origins(["https://ok.example.com", entry])
            .unwrap_err();
        assert_eq!(bad.origin(), entry);
        assert!(
            bad.to_string()
                .starts_with(&format!("{entry:?} is not an origin: ")),
            "{bad}"
        );
    }
}
