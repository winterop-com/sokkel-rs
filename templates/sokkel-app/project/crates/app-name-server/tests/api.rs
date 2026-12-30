//! The API over a fresh database per test: health, accounts, and notes,
//! the example resource.

// Tests may unwrap and panic: a panic is how a test fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use app_name_server::{AppState, app, config, migrate};
use axum::http::StatusCode;
use common::Client;
use serde_json::json;
use sqlx::PgPool;

#[sqlx::test(migrations = false)]
async fn health_says_the_server_and_its_database_answer(db: PgPool) {
    let c = Client::new(db).await;
    let answer = c.get("/api/health", None).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.body["status"], "ok");
    assert_eq!(answer.body["database"], true);
}

#[sqlx::test(migrations = false)]
async fn signing_up_in_and_out(db: PgPool) {
    let c = Client::new(db).await;
    let token = c.sign_up("ada").await;
    let me = c.get("/api/me", Some(&token)).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.body["email"], "ada@example.org");
    assert_eq!(me.body["roles"], json!(["member"]));

    let taken = c
        .post(
            "/api/auth/sign-up",
            None,
            json!({ "email": "ADA@example.org", "password": "another long password" }),
        )
        .await;
    assert_eq!(taken.status, StatusCode::CONFLICT);
    assert_eq!(taken.body["code"], "email_taken");

    let wrong = c
        .post(
            "/api/auth/sign-in",
            None,
            json!({ "email": "ada@example.org", "password": "not the password" }),
        )
        .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.body["code"], "bad_credentials");

    let signed = c
        .post(
            "/api/auth/sign-in",
            None,
            json!({ "email": "ada@example.org", "password": "a long enough password" }),
        )
        .await;
    assert_eq!(signed.status, StatusCode::OK);

    let out = c
        .call(axum::http::Method::POST, "/api/auth/sign-out", Some(&token), None)
        .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    let gone = c.get("/api/me", Some(&token)).await;
    assert_eq!(gone.status, StatusCode::UNAUTHORIZED);
    assert_eq!(gone.body["code"], "unauthorized");
}

#[sqlx::test(migrations = false)]
async fn repeated_wrong_passwords_lock_the_email(db: PgPool) {
    let c = Client::new(db).await;
    c.sign_up("bo").await;
    let wrong = json!({ "email": "bo@example.org", "password": "not the password" });
    for _ in 0..5 {
        c.post("/api/auth/sign-in", None, wrong.clone()).await;
    }
    let locked = c.post("/api/auth/sign-in", None, wrong).await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(locked.body["code"], "locked_out");
    assert!(locked.headers.contains_key("retry-after"));
}

#[sqlx::test(migrations = false)]
async fn an_account_request_with_a_large_body_is_refused(db: PgPool) {
    let c = Client::new(db).await;
    let large = c
        .post(
            "/api/auth/sign-up",
            None,
            json!({
                "email": "ada@example.org",
                "password": "a long enough password",
                "label": "a".repeat(20_000),
            }),
        )
        .await;
    assert_eq!(large.status, StatusCode::BAD_REQUEST, "{}", large.body);
    assert_eq!(large.body["code"], "bad_request");
}

#[sqlx::test(migrations = false)]
async fn the_api_reference_is_off_by_default(db: PgPool) {
    let c = Client::new(db).await;
    let page = c.get("/api/docs", None).await;
    assert_eq!(page.status, StatusCode::NOT_FOUND);
    // The document of the API is always served.
    let document = c.get("/api/openapi.json", None).await;
    assert_eq!(document.status, StatusCode::OK);
}

#[sqlx::test(migrations = false)]
async fn the_setting_turns_the_api_reference_on(db: PgPool) {
    migrate(&db).await.unwrap();
    let server = config::Server {
        listen: "127.0.0.1:0".to_owned(),
        secure_cookies: false,
        allowed_hosts: Vec::new(),
        api_reference: true,
        stop_seconds: 25,
    };
    let c = Client {
        app: app(AppState::new(db.clone()).with_server(&server)),
        db,
    };
    let page = c.get("/api/docs", None).await;
    assert_eq!(page.status, StatusCode::OK);
    let kind = page.headers["content-type"].to_str().unwrap();
    assert!(kind.starts_with("text/html"), "{kind}");
}

#[sqlx::test(migrations = false)]
async fn notes_are_written_and_listed_by_their_own_author(db: PgPool) {
    let c = Client::new(db).await;
    let ada = c.sign_up("ada").await;
    let bo = c.sign_up("bo").await;
    for title in ["First", "  Second  "] {
        let written = c
            .post(
                "/api/notes",
                Some(&ada),
                json!({ "title": title, "text": "Some text." }),
            )
            .await;
        assert_eq!(written.status, StatusCode::CREATED, "{}", written.body);
    }
    let mine = c.get("/api/notes", Some(&ada)).await;
    assert_eq!(mine.status, StatusCode::OK);
    let titles: Vec<&str> = mine
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["Second", "First"]);

    let one = c.get("/api/notes?limit=1", Some(&ada)).await;
    assert_eq!(one.body.as_array().unwrap().len(), 1);

    let theirs = c.get("/api/notes", Some(&bo)).await;
    assert_eq!(theirs.body, json!([]));
}

#[sqlx::test(migrations = false)]
async fn notes_need_a_session(db: PgPool) {
    let c = Client::new(db).await;
    let answer = c.get("/api/notes", None).await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body["code"], "unauthorized");
}

#[sqlx::test(migrations = false)]
async fn a_refused_note_is_a_problem_with_its_code(db: PgPool) {
    let c = Client::new(db).await;
    let ada = c.sign_up("ada").await;
    let refused = c
        .post("/api/notes", Some(&ada), json!({ "title": " " }))
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.headers["content-type"],
        sokkel_problems::CONTENT_TYPE
    );
    assert_eq!(refused.body["code"], "bad_title");
    assert_eq!(refused.body["detail"], "A title is 1 to 120 characters.");

    for note in [
        json!({ "title": "a\0" }),
        json!({ "title": "a", "text": "b\0" }),
    ] {
        let refused = c.post("/api/notes", Some(&ada), note).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
        assert_eq!(refused.body["code"], "bad_character");
    }

    let unreadable = c
        .post("/api/notes", Some(&ada), json!({ "text": "no title" }))
        .await;
    assert_eq!(unreadable.status, StatusCode::BAD_REQUEST);
    assert_eq!(unreadable.body["code"], "bad_request");
    let notes = c.get("/api/notes", Some(&ada)).await;
    assert_eq!(notes.body, json!([]));
}

#[test]
fn every_operation_says_what_it_does_and_who_may_call_it() {
    let doc = serde_json::to_value(app_name_server::api_doc()).unwrap();
    let mut gaps = Vec::new();
    for (path, item) in doc["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            let name = format!("{} {path}", method.to_uppercase());
            if op["summary"].as_str().unwrap_or_default().trim().is_empty() {
                gaps.push(format!("{name}: no summary"));
            }
            let description = op["description"].as_str().unwrap_or_default();
            if !description.contains("**Who:**") {
                gaps.push(format!("{name}: no **Who:** line"));
            }
            if op["tags"].as_array().is_none_or(Vec::is_empty) {
                gaps.push(format!("{name}: no tag"));
            }
        }
    }
    assert!(gaps.is_empty(), "{gaps:#?}");
}

#[test]
fn every_code_sent_is_in_the_guide() {
    let guide = include_str!("../../../docs/api.md");
    let doc = serde_json::to_string(&app_name_server::api_doc()).unwrap();
    // The codes the operations name in their responses, as `(`code`)`.
    let named: Vec<&str> = doc
        .split("(`")
        .skip(1)
        .filter_map(|rest| rest.split_once("`)").map(|(code, _)| code))
        .filter(|code| code.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
        .collect();
    assert!(!named.is_empty());
    for code in named {
        assert!(
            guide.contains(&format!("| `{code}` |")),
            "{code} is sent but docs/api.md does not list it"
        );
    }
}

/// A web app's request from its own page: it names itself, and the
/// browser says the page is this origin's.
const WEB_APP: [(&str, &str); 3] = [
    ("x-client", "app"),
    ("sec-fetch-site", "same-origin"),
    ("host", "app.example"),
];

#[sqlx::test(migrations = false)]
async fn a_web_app_keeps_its_session_in_a_cookie(db: PgPool) {
    use axum::http::Method;

    let c = Client::new(db).await;
    let credentials = json!({ "email": "ada@example.org", "password": "a long enough password" });
    let signed = c
        .call_with(Method::POST, "/api/auth/sign-up", &WEB_APP, Some(credentials))
        .await;
    assert_eq!(signed.status, StatusCode::CREATED, "{}", signed.body);
    assert!(signed.body.get("token").is_none(), "no token for the page");
    assert_eq!(signed.body["me"]["email"], "ada@example.org");
    let set = signed.headers["set-cookie"].to_str().unwrap();
    let (pair, attributes) = set.split_once("; ").unwrap();
    let (name, token) = pair.split_once('=').unwrap();
    assert_eq!(name, "app_name_session_app");
    assert_eq!(
        attributes,
        "Path=/api; Max-Age=34560000; HttpOnly; SameSite=Strict"
    );

    let cookie = format!("{name}={token}");
    let with_cookie = |extra: &[(&'static str, &'static str)]| {
        let mut headers: Vec<(&str, &str)> = vec![("cookie", cookie.as_str())];
        headers.extend_from_slice(extra);
        headers
    };
    let me = c
        .call_with(Method::GET, "/api/me", &with_cookie(&WEB_APP), None)
        .await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.body["email"], "ada@example.org");

    // Without `X-Client` the cookie does not count.
    let unnamed = c
        .call_with(Method::GET, "/api/me", &with_cookie(&[]), None)
        .await;
    assert_eq!(unnamed.status, StatusCode::UNAUTHORIZED);

    // A page on another site that posts with the cookie is refused.
    let forged = c
        .call_with(
            Method::POST,
            "/api/notes",
            &with_cookie(&[("x-client", "app"), ("sec-fetch-site", "cross-site")]),
            Some(json!({ "title": "Forged" })),
        )
        .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    assert_eq!(forged.body["code"], "cross_site");

    let written = c
        .call_with(
            Method::POST,
            "/api/notes",
            &with_cookie(&WEB_APP),
            Some(json!({ "title": "Mine" })),
        )
        .await;
    assert_eq!(written.status, StatusCode::CREATED, "{}", written.body);

    let out = c
        .call_with(Method::POST, "/api/auth/sign-out", &with_cookie(&WEB_APP), None)
        .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert!(
        out.headers["set-cookie"]
            .to_str()
            .unwrap()
            .starts_with("app_name_session_app=; Path=/api; Max-Age=0;")
    );
    let gone = c
        .call_with(Method::GET, "/api/me", &with_cookie(&WEB_APP), None)
        .await;
    assert_eq!(gone.status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = false)]
async fn signing_in_from_another_site_is_refused(db: PgPool) {
    use axum::http::Method;

    let c = Client::new(db).await;
    c.sign_up("ada").await;
    let credentials = json!({ "email": "ada@example.org", "password": "a long enough password" });
    let forged = c
        .call_with(
            Method::POST,
            "/api/auth/sign-in",
            &[
                ("x-client", "app"),
                ("origin", "https://elsewhere.example"),
                ("host", "app.example"),
            ],
            Some(credentials),
        )
        .await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    assert_eq!(forged.body["code"], "cross_site");
    assert!(!forged.headers.contains_key("set-cookie"));
}
