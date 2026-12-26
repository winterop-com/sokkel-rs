//! The App Name server: one HTTP service over Postgres, and the web app
//! built into it. [`app`] builds the router; [`api_doc`] the OpenAPI
//! document the web app's types are generated from.
//!
//! This crate is the program, not the rules: those are in
//! `app-name-domain`, with no I/O. This crate is everything around them.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`http`] | The routes under `/api`, each described for OpenAPI with utoipa, [`http::error`], the one table of every refusal's status and code, and [`http::live`], the live feed on `sokkel-live` |
//! | [`store`] | The Postgres adapter: the domain's ports over the database |
//! | [`access`] | The roles an account holds |
//! | [`state`] | [`AppState`], what every handler shares |
//! | [`config`] | The server's [`config::Settings`], from defaults, `.env`, `app-name.toml` or `app-name.yaml`, a secrets directory and the environment |
//! | [`telemetry`] | The log, and OpenTelemetry export over OTLP when an endpoint is set |
//! | [`web`] | The web app's build, compiled in and served at `/` (`sokkel-webapps`) |
//!
//! # A request's path
//!
//! A request passes the guard against requests another site causes
//! (`sokkel-accounts`' `CrossSiteGuard`) first. A handler in [`http`]
//! reads it and, for a route that needs a session, the bearer token or
//! the web app's session cookie, which `sokkel-accounts`' `SignedIn`
//! extractor turns into the caller. It calls one use case of the domain
//! over the [`store`], and turns the result into JSON, or a refusal into
//! a problem with a stable `code`. A request no route under `/api`
//! answers goes to the web app ([`web`]): a file of its build, or its
//! page with its Content-Security-Policy, or `404`.
//!
//! # The binary
//!
//! `app-name` (`src/main.rs`) serves (`app-name serve`, the default:
//! migrate, then listen on `server.listen`), migrates (`app-name migrate`,
//! which makes the database first when it is not there), grants a role
//! (`app-name grant <email> <role>`), prints the OpenAPI document
//! (`app-name openapi`, which `make api` writes to
//! `web/packages/api/openapi.json`) and explains its settings
//! (`app-name config explain`, `app-name config template`).
//!
//! # Tests
//!
//! The tests in `tests/` drive the real router over a fresh Postgres
//! database each (`#[sqlx::test]`), so they need `make db`.

pub mod access;
pub mod config;
pub mod http;
pub mod state;
pub mod store;
pub mod telemetry;
pub mod web;

use axum::Router;
use sokkel_webapps::WebApps;
use utoipa::OpenApi;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa_axum::router::OpenApiRouter;
use utoipa_scalar::{Scalar, Servable};

pub use state::AppState;

/// The migrations in `migrations/`, compiled in.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

/// Apply every migration: the accounts' tables first (`sokkel-accounts`,
/// in its own history table), then this server's, which may refer to
/// them.
pub async fn migrate(db: &sqlx::PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sokkel_accounts::postgres::MIGRATOR.run(db).await?;
    MIGRATOR.run(db).await
}

#[derive(OpenApi)]
#[openapi(
    info(title = "App Name", description = include_str!("../../../docs/api.md")),
    modifiers(&BearerAuth),
    components(schemas(http::live::ServerMessage, http::live::ClientMessage)),
    tags(
        (name = "account", description = "Signing up, in and out, and who is signed in."),
        (name = "notes", description = "Notes, the example resource: each account's own."),
        (name = "live", description = "The live feed: changes as they happen, over a WebSocket."),
        (name = "service", description = "The server itself."),
    ),
)]
struct ApiDoc;

struct BearerAuth;

impl utoipa::Modify for BearerAuth {
    fn modify(&self, api: &mut utoipa::openapi::OpenApi) {
        let components = api.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .description(Some(
                        "A session's token, from signing up or in. It ends when signed out, \
                         or after 30 days unused. A web app that sends `X-Client` gets its \
                         session in an `HttpOnly` cookie instead, which counts only on \
                         requests that send `X-Client` too.",
                    ))
                    .build(),
            ),
        );
    }
}

fn split() -> (Router<AppState>, utoipa::openapi::OpenApi) {
    let (router, mut api) = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .nest("/api", http::router())
        .split_for_parts();
    unauthorized(&mut api);
    // Every error answers `application/problem+json`, as it is sent.
    sokkel_problems::openapi::problem_responses(&mut api);
    (router, api)
}

/// Every operation that needs a session can answer 401, because the
/// session is checked before the handler runs: said once here rather than
/// on each operation.
fn unauthorized(api: &mut utoipa::openapi::OpenApi) {
    use utoipa::openapi::{RefOr, ResponseBuilder, content::ContentBuilder};
    let problem = ContentBuilder::new()
        .schema(Some(RefOr::Ref(utoipa::openapi::Ref::from_schema_name(
            "Problem",
        ))))
        .build();
    let unauthorized = ResponseBuilder::new()
        .description("No session: no `Authorization` header or session cookie, or one that names a session that has ended (`unauthorized`).")
        .content("application/json", problem)
        .build();
    for item in api.paths.paths.values_mut() {
        for op in [
            &mut item.get,
            &mut item.put,
            &mut item.post,
            &mut item.delete,
            &mut item.patch,
        ]
        .into_iter()
        .flatten()
        {
            if op.security.as_ref().is_some_and(|s| !s.is_empty()) {
                op.responses
                    .responses
                    .insert("401".to_owned(), RefOr::T(unauthorized.clone()));
            }
        }
    }
}

/// The OpenAPI document of every route.
pub fn api_doc() -> utoipa::openapi::OpenApi {
    split().1
}

/// The whole service: the API under `/api`, its reference at `/api/docs`
/// when `server.api_reference` is on, and the web app's build at `/`
/// ([`web::apps`]), behind the guard
/// against requests another site causes (the web app's session rides on
/// a cookie, which the browser sends whatever page caused the request).
pub fn app(state: AppState) -> Router {
    app_serving(state, web::apps())
}

/// [`app`] serving `apps` as the web app: what tests serve a build of
/// their own with.
pub fn app_serving(state: AppState, apps: WebApps) -> Router {
    let (mut router, api) = split();
    // The page of the reference loads a script from another host, so the
    // server serves it only when the settings turn it on.
    if state.api_reference {
        router = router.merge(Scalar::with_url("/api/docs", api.clone()));
    }
    router
        .route(
            "/api/openapi.json",
            axum::routing::get(move || async move { axum::Json(api) }),
        )
        // What no route answers: a file of the web app, or its page. Inside
        // the guard, so its host list covers the pages too.
        .fallback_service(apps)
        // Outside any CORS layer, were one ever added: it must never
        // consent to another site's requests, or the cookie is theirs.
        .layer(state.guard.clone())
        .layer(sokkel_telemetry::http::HttpLayer::new(state.http.clone()))
        .with_state(state)
}
