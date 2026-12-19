//! An axum server with accounts: claiming a fresh installation, signing
//! up, in and out, a route for signed-in accounts, one for admins only,
//! and the lockout after repeated wrong passwords. A browser that names
//! its client (`X-Client: web`) gets its session in an `HttpOnly` cookie
//! instead of the answer, and the cross-site guard stands in front.
//!
//! ```sh
//! createdb accounts_example
//! DATABASE_URL=postgres://localhost/accounts_example cargo run --example sign_in
//! ```
//!
//! It makes its tables, prints the setup code while unclaimed, and serves
//! on `127.0.0.1:3400` (`ADDR` to change). Then, with `curl`:
//!
//! ```sh
//! curl -s localhost:3400/sign-up -H 'content-type: application/json' \
//!   -d '{"email": "ada@example.org", "password": "correct horse battery"}'
//! curl -s localhost:3400/me -H "authorization: Bearer <token>"
//! curl -si localhost:3400/sign-in -H 'x-client: web' -H 'content-type: application/json' \
//!   -d '{"email": "ada@example.org", "password": "correct horse battery"}'
//! ```
//!
//! `cargo run --example sign_in -- check` instead runs every route once,
//! in-process, printing each answer, and exits.

use std::net::SocketAddr;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use sokkel_accounts::axum::{Authenticator, CrossSiteGuard, SessionCookie, SetCookie, SignedIn};
use sokkel_accounts::postgres::{Account, Accounts, Caller, Error, MIGRATOR, NewSession};
use sokkel_accounts::{Role, RoleSet, SetupCode};
use sokkel_problems::Problem;

/// What an account may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Access {
    Member,
    Admin,
}

impl Role for Access {
    const ALL: &'static [Access] = &[Access::Member, Access::Admin];

    fn name(self) -> &'static str {
        match self {
            Access::Member => "member",
            Access::Admin => "admin",
        }
    }

    /// An admin may do what a member may.
    fn implies(self, other: Access) -> bool {
        self == other || self == Access::Admin
    }
}

/// The server's state: the accounts, the setup code and the session
/// cookie.
#[derive(Clone)]
struct App {
    accounts: Accounts<Access>,
    setup_code: SetupCode,
    cookie: SessionCookie,
}

/// The extractor asks the state who holds a token, and which cookie a
/// browser's is in.
impl Authenticator for App {
    type Account = Caller<Access>;

    async fn authenticate(&self, token: &str) -> Result<Option<Caller<Access>>, Problem> {
        Ok(self.accounts.authenticate(token).await?)
    }

    fn session_cookie(&self) -> Option<&SessionCookie> {
        Some(&self.cookie)
    }
}

/// An error as an answer: a problem, with `Retry-After` for a lockout.
struct ApiError(Error);

impl From<Error> for ApiError {
    fn from(error: Error) -> ApiError {
        ApiError(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let retry_after = match &self.0 {
            Error::LockedOut { retry_after } | Error::TooManyTries { retry_after } => {
                Some(retry_after.as_secs().max(1))
            }
            _ => None,
        };
        let mut response = Problem::from(self.0).into_response();
        if let Some(seconds) = retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

#[derive(Deserialize)]
struct Credentials {
    email: String,
    password: String,
    #[serde(default)]
    label: String,
}

#[derive(Deserialize)]
struct Claim {
    setup_code: String,
    email: String,
    password: String,
}

#[derive(Serialize)]
struct Me {
    id: String,
    email: String,
    roles: RoleSet<Access>,
}

impl From<&Account<Access>> for Me {
    fn from(account: &Account<Access>) -> Me {
        Me {
            id: account.id().to_string(),
            email: account.email().as_str().to_owned(),
            roles: account.roles().clone(),
        }
    }
}

/// A session just opened: the token, unless it went into a cookie.
#[derive(Serialize)]
struct Signed {
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    me: Me,
}

/// The new session handed over: in the client's cookie, or in the answer.
fn signed(app: &App, headers: &HeaderMap, new: NewSession<Access>) -> (SetCookie, Json<Signed>) {
    let me = Me::from(&new.account);
    let (cookie, token) = app.cookie.hand_over(headers, new.token);
    let token = token.map(|t| t.into_string());
    (cookie, Json(Signed { token, me }))
}

/// Anyone signs up, as a member.
async fn sign_up(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Credentials>,
) -> Result<(StatusCode, SetCookie, Json<Signed>), ApiError> {
    let new = app
        .accounts
        .sign_up(
            &body.email,
            &body.password,
            RoleSet::new([Access::Member]),
            &body.label,
        )
        .await?;
    let (cookie, signed) = signed(&app, &headers, new);
    Ok((StatusCode::CREATED, cookie, signed))
}

/// Anyone signs in; five wrong passwords in 15 minutes lock the email.
async fn sign_in(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Credentials>,
) -> Result<(SetCookie, Json<Signed>), ApiError> {
    let new = app
        .accounts
        .sign_in(&body.email, &body.password, &body.label)
        .await?;
    Ok(signed(&app, &headers, new))
}

/// The signed-in account ends this session, and its cookie.
async fn sign_out(
    State(app): State<App>,
    headers: HeaderMap,
    signed_in: SignedIn<Caller<Access>>,
) -> Result<(SetCookie, StatusCode), ApiError> {
    app.accounts.sign_out(signed_in.token().as_str()).await?;
    Ok((app.cookie.clear(&headers), StatusCode::NO_CONTENT))
}

/// The signed-in account.
async fn me(
    State(app): State<App>,
    signed_in: SignedIn<Caller<Access>>,
) -> Result<Json<Me>, Problem> {
    let account = app
        .accounts
        .account(signed_in.account.account)
        .await?
        .ok_or_else(Problem::unauthorized)?;
    Ok(Json(Me::from(&account)))
}

/// For admins only.
async fn admin(signed_in: SignedIn<Caller<Access>>) -> Result<&'static str, Problem> {
    signed_in.account.require(Access::Admin)?;
    Ok("Only admins see this.\n")
}

/// The first admin claims the installation with the setup code.
async fn claim(
    State(app): State<App>,
    headers: HeaderMap,
    Json(body): Json<Claim>,
) -> Result<(StatusCode, SetCookie, Json<Signed>), ApiError> {
    let new = app
        .accounts
        .claim(
            &app.setup_code,
            &body.setup_code,
            &body.email,
            &body.password,
            RoleSet::new([Access::Member, Access::Admin]),
            "",
        )
        .await?;
    let (cookie, signed) = signed(&app, &headers, new);
    Ok((StatusCode::CREATED, cookie, signed))
}

fn router(app: App) -> Router {
    Router::new()
        .route("/setup/claim", post(claim))
        .route("/sign-up", post(sign_up))
        .route("/sign-in", post(sign_in))
        .route("/sign-out", post(sign_out))
        .route("/me", get(me))
        .route("/admin", get(admin))
        .with_state(app)
        // A session cookie is sent whatever page caused the request: refuse
        // what another site's page makes a browser send.
        .layer(CrossSiteGuard::new())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL")
        .map_err(|_| "set DATABASE_URL to a database the example may create tables in")?;
    let pool = sqlx::PgPool::connect(&url).await?;
    MIGRATOR.run(&pool).await?;
    let app = App {
        accounts: Accounts::new(pool),
        setup_code: SetupCode::generate(),
        cookie: SessionCookie::new("session"),
    };

    if std::env::args().nth(1).as_deref() == Some("check") {
        return check(app).await;
    }

    if !app.accounts.is_claimed().await? {
        // The one place a setup code is printed: the operator reads it here.
        println!(
            "Unclaimed: POST /setup/claim with the setup code {}",
            app.setup_code.as_str()
        );
    }
    let addr: SocketAddr = std::env::var("ADDR")
        .unwrap_or_else(|_| "127.0.0.1:3400".to_owned())
        .parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("Listening on http://{addr}");
    axum::serve(listener, router(app)).await?;
    Ok(())
}

/// One request to `router`, printed with its status; the JSON answer.
async fn call(
    router: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: serde_json::Value,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    use tower::ServiceExt as _;

    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = request.body(axum::body::Body::from(body.to_string()))?;
    let response = router.clone().oneshot(request).await?;
    let status = response.status();
    let retry = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(|seconds| format!(" (Retry-After: {seconds})"))
        .unwrap_or_default();
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await?
        .to_bytes();
    println!("{method} {path} -> {status}{retry}");
    Ok(serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned().into()))
}

/// Every route once, in-process, with what each answers.
async fn check(app: App) -> Result<(), Box<dyn std::error::Error>> {
    let router = router(app.clone());
    let none = serde_json::Value::Null;
    let email = format!("member-{}@example.org", uuid::Uuid::now_v7().simple());
    let creds = |password: &str| serde_json::json!({ "email": email, "password": password });

    let signed = call(
        &router,
        "POST",
        "/sign-up",
        None,
        creds("correct horse battery"),
    )
    .await?;
    let token = signed["token"].as_str().unwrap_or_default().to_owned();
    let me = call(&router, "GET", "/me", Some(&token), none.clone()).await?;
    println!("  me: {me}");
    call(&router, "GET", "/me", None, none.clone()).await?;
    let refused = call(&router, "GET", "/admin", Some(&token), none.clone()).await?;
    println!("  {}", refused["detail"]);

    // A browser naming its client gets a cookie, and no token in the answer.
    let browser = axum::http::Request::post("/sign-in")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-client", "web")
        .body(axum::body::Body::from(
            creds("correct horse battery").to_string(),
        ))?;
    let response = tower::ServiceExt::oneshot(router.clone(), browser).await?;
    println!(
        "POST /sign-in (x-client: web) -> {}, set-cookie: {}",
        response.status(),
        response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(';'))
            .map(|(pair, rest)| format!(
                "{}=<token>;{rest}",
                pair.split('=').next().unwrap_or_default()
            ))
            .unwrap_or_default()
    );
    // The same from a page on another site is refused.
    let forged = axum::http::Request::post("/sign-out")
        .header("sec-fetch-site", "cross-site")
        .header(header::COOKIE, "session_web=anything")
        .header("x-client", "web")
        .body(axum::body::Body::empty())?;
    let response = tower::ServiceExt::oneshot(router.clone(), forged).await?;
    println!("POST /sign-out from another site -> {}", response.status());

    for _ in 0..5 {
        call(&router, "POST", "/sign-in", None, creds("wrong password")).await?;
    }
    let locked = call(
        &router,
        "POST",
        "/sign-in",
        None,
        creds("correct horse battery"),
    )
    .await?;
    println!("  {}", locked["detail"]);

    if !app.accounts.is_claimed().await? {
        let admin = serde_json::json!({
            "setup_code": app.setup_code.as_str().to_lowercase(),
            "email": format!("admin-{}@example.org", uuid::Uuid::now_v7().simple()),
            "password": "correct horse battery",
        });
        let claimed = call(&router, "POST", "/setup/claim", None, admin).await?;
        let admin_token = claimed["token"].as_str().unwrap_or_default().to_owned();
        let welcome = call(&router, "GET", "/admin", Some(&admin_token), none.clone()).await?;
        println!("  {welcome}");
    }

    call(&router, "POST", "/sign-out", Some(&token), none.clone()).await?;
    call(&router, "GET", "/me", Some(&token), none).await?;
    Ok(())
}
