//! A small service whose handlers fail with problems: a domain error
//! mapped in one place, a request body that cannot be read, field errors,
//! and a server error whose cause is logged and not sent. It sends a few
//! requests to itself and prints each answer.
//!
//! ```sh
//! cargo run --example service
//! ```

use axum::Router;
use axum::body::Body;
use axum::extract::{FromRequest, Path, State};
use axum::http::Request;
use axum::routing::{get, post};
use http_body_util::BodyExt;
use serde::Deserialize;
use sokkel_problems::{FieldError, Problem, Result};
use tower::ServiceExt;

/// A JSON body whose rejection is a problem rather than axum's plain text.
#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(Problem))]
struct Json<T>(T);

/// What the domain refuses, in its own words.
#[derive(Debug)]
enum OrderError {
    NoSuchOrder,
    AlreadyShipped,
}

impl From<OrderError> for Problem {
    fn from(e: OrderError) -> Problem {
        match e {
            OrderError::NoSuchOrder => Problem::not_found("No such order."),
            OrderError::AlreadyShipped => {
                Problem::conflict("shipped", "The order has shipped and can no longer change.")
            }
        }
    }
}

#[derive(Deserialize)]
struct NewOrder {
    email: String,
    quantity: u32,
}

async fn cancel(Path(id): Path<u64>) -> Result<&'static str> {
    match id {
        1 => Ok("cancelled"),
        2 => Err(OrderError::AlreadyShipped.into()),
        _ => Err(OrderError::NoSuchOrder.into()),
    }
}

async fn place(Json(order): Json<NewOrder>) -> Result<&'static str> {
    let mut errors = Vec::new();
    if !order.email.contains('@') {
        errors.push(FieldError::new("#/email", "Not an email address.").with_code("bad_email"));
    }
    if !(1..=20).contains(&order.quantity) {
        errors.push(FieldError::new("#/quantity", "Order 1 to 20.").with_code("bad_quantity"));
    }
    if errors.is_empty() {
        Ok("placed")
    } else {
        Err(Problem::unprocessable("invalid", "Some fields need a look.").with_errors(errors))
    }
}

async fn report(State(database_up): State<bool>) -> Result<&'static str> {
    if database_up {
        return Ok("report");
    }
    let cause = std::io::Error::other("connection refused by 10.0.0.5:5432");
    Err(Problem::internal().with_cause(cause))
}

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    // Server errors are logged through `tracing`; a subscriber would print
    // them. Without one they are dropped, which keeps this output short.
    let app = Router::new()
        .route("/orders/{id}/cancel", post(cancel))
        .route("/orders", post(place))
        .route("/report", get(report))
        .with_state(false);

    let requests = [
        ("POST", "/orders/1/cancel", None),
        ("POST", "/orders/2/cancel", None),
        ("POST", "/orders/9/cancel", None),
        (
            "POST",
            "/orders",
            Some(r#"{"email": "someone", "quantity": 99}"#),
        ),
        ("POST", "/orders", Some(r#"{"email": "a@b.c"}"#)),
        ("GET", "/report", None),
    ];
    for (method, uri, body) in requests {
        let mut request = Request::builder().method(method).uri(uri);
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let request = request.body(body.map_or_else(Body::empty, Body::from))?;
        let response = app.clone().oneshot(request).await?;
        let status = response.status();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        let bytes = response.into_body().collect().await?.to_bytes();
        println!("{method} {uri} -> {status} {content_type}");
        println!("  {}\n", String::from_utf8_lossy(&bytes));
    }
    Ok(())
}
