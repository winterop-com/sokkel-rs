//! The HTTP adapter: every route under `/api`.
//!
//! A handler turns a request into a use case call, and the result into a
//! response; refusals become problems through the table in [`error`].
//! Every route is described with `#[utoipa::path]` and registered with
//! `routes!`, so the OpenAPI document lists it.

mod account;
pub mod error;
pub mod extract;
mod health;
pub mod live;
pub mod notes;

use utoipa_axum::router::OpenApiRouter;

use crate::state::AppState;

/// Every route, as the API document lists them.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(health::router())
        .merge(account::router())
        .merge(notes::router())
        .merge(live::router())
}
