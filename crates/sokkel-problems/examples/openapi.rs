//! An OpenAPI document for an API whose errors are problems: the
//! `Problem` schema in the components, and every error response marked
//! `application/problem+json`. Prints the document.
//!
//! ```sh
//! cargo run --example openapi --features utoipa
//! ```

use sokkel_problems::{Problem, openapi::problem_responses};
use utoipa::OpenApi;

/// Cancel an order.
#[utoipa::path(
    post,
    path = "/orders/{id}/cancel",
    params(("id" = u64, Path, description = "The order")),
    responses(
        (status = 200, body = String, description = "Cancelled"),
        (status = 404, body = Problem, description = "`not_found`: no such order"),
        (status = 409, body = Problem, description = "`shipped`: the order has shipped"),
    )
)]
#[allow(dead_code)]
async fn cancel() {}

#[derive(OpenApi)]
#[openapi(
    info(title = "Orders", description = "Placing and cancelling orders."),
    paths(cancel)
)]
struct Api;

fn main() -> Result<(), serde_json::Error> {
    let mut api = Api::openapi();
    problem_responses(&mut api);
    println!("{}", api.to_pretty_json()?);
    Ok(())
}
