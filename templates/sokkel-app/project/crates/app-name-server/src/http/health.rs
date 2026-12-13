//! Whether the service and its database answer.

use axum::extract::State;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::extract::Json;
use crate::state::AppState;

/// Whether the server and its database answer.
#[derive(Serialize, ToSchema)]
pub struct Health {
    /// `ok`, or `degraded` when the database does not answer.
    pub status: String,
    /// The server's version, as built.
    pub version: String,
    /// Whether the database answered.
    pub database: bool,
}

/// The health route.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(health))
}

/// Whether the server answers
///
/// Says whether the server and its database answer, and the server's
/// version. It answers 200 while the server runs; a database that does not
/// answer makes `status` `degraded`.
///
/// **Who:** anyone, signed in or not.
#[utoipa::path(get, path = "/health", tag = "service",
    responses((status = OK, body = Health, description = "The server answers; `status` says how it is")))]
async fn health(State(state): State<AppState>) -> Json<Health> {
    let database = sqlx::query("select 1").execute(&state.db).await.is_ok();
    Json(Health {
        status: if database { "ok" } else { "degraded" }.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        database,
    })
}
