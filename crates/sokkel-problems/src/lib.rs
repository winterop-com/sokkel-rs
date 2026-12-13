//! Errors for HTTP APIs, sent as RFC 9457 problem details: a status, a
//! stable code a client branches on, and a message for people.
//!
//! A handler that cannot do what was asked returns a [`Problem`]. With
//! the `axum` feature (on by default) it is a response: the body is
//! `application/problem+json`, a server error is logged with its cause,
//! and the cause never reaches the caller.
//!
//! - [Quick start](#quick-start)
//! - [What is sent](#what-is-sent)
//! - [Constructors](#constructors)
//! - [Server errors and their causes](#server-errors-and-their-causes)
//! - [Field errors](#field-errors)
//! - [Your own errors](#your-own-errors)
//! - [Request extractors](#request-extractors)
//! - [OpenAPI](#openapi)
//! - [Clients](#clients)
//! - [Features](#features)
//!
//! Runnable programs are in the crate's `examples/` directory:
//! `cargo run --example service`, and `cargo run --example openapi
//! --features utoipa`.
//!
//! # Quick start
//!
//! ```
//! use axum::{Router, extract::Path, routing::get};
//! use sokkel_problems::{Problem, Result};
//!
//! async fn order(Path(id): Path<u64>) -> Result<String> {
//!     if id != 1 {
//!         return Err(Problem::not_found("No such order."));
//!     }
//!     Ok("one order".to_owned())
//! }
//!
//! let app: Router = Router::new().route("/orders/{id}", get(order));
//! ```
//!
//! A request for `/orders/2` gets `404` with this body:
//!
//! ```json
//! {
//!   "type": "about:blank",
//!   "title": "Not Found",
//!   "status": 404,
//!   "detail": "No such order.",
//!   "code": "not_found"
//! }
//! ```
//!
//! # What is sent
//!
//! | Member | Meaning |
//! |---|---|
//! | `type` | A URI naming the kind of problem; [`ABOUT_BLANK`] unless set ([`Problem::with_type`]) |
//! | `title` | A short summary: the status's reason phrase, unless set ([`Problem::with_title`]) |
//! | `status` | The HTTP status, repeated in the body |
//! | `detail` | What went wrong, in words for people; may change wording at any time |
//! | `code` | Stable and machine-readable, such as `not_found`: what a client branches on |
//! | `instance` | A URI naming this occurrence; only when set ([`Problem::with_instance`]) |
//! | `errors` | What is wrong with each field; only when there are some ([`FieldError`]) |
//!
//! `code` and `errors` are extension members, which RFC 9457 allows.
//! The code is the contract: keep one status per code, list the codes
//! where the API is documented, and let clients show their own words for
//! a code, falling back to `detail`.
//!
//! # Constructors
//!
//! | Constructor | Status | Code |
//! |---|---|---|
//! | [`Problem::bad_request`] | 400 | yours |
//! | [`Problem::unauthorized`] | 401 | `unauthorized` |
//! | [`Problem::forbidden`] | 403 | `forbidden` |
//! | [`Problem::not_found`] | 404 | `not_found` |
//! | [`Problem::conflict`] | 409 | yours |
//! | [`Problem::gone`] | 410 | yours |
//! | [`Problem::unprocessable`] | 422 | yours |
//! | [`Problem::too_many_requests`] | 429 | yours |
//! | [`Problem::internal`] | 500 | `internal` |
//! | [`Problem::unavailable`] | 503 | `unavailable` |
//! | [`Problem::new`] | any | yours |
//!
//! ```
//! use http::StatusCode;
//! use sokkel_problems::Problem;
//!
//! let taken = Problem::conflict("email_taken", "That email already has an account.");
//! let declined = Problem::new(StatusCode::PAYMENT_REQUIRED, "card_declined", "The card was declined.");
//! assert_eq!((taken.status().as_u16(), declined.title()), (409, "Payment Required"));
//! ```
//!
//! # Server errors and their causes
//!
//! A server error says only that something went wrong; what went wrong is
//! for the log. [`Problem::with_cause`] keeps any error (or a `String`)
//! with the problem: when a 5xx problem becomes a response it is logged at
//! error level through `tracing`, with its code, detail and cause, and the
//! body holds none of the cause. Client errors (4xx) are not logged.
//!
//! A problem made where it may never be answered (in a background task,
//! or converted from an error in code that may drop it) can be logged
//! where it happens with [`Problem::log_now`]; answering it later does not
//! log it twice. `Display` includes the cause too, for logging a problem
//! by hand.
//!
//! ```
//! use sokkel_problems::Problem;
//!
//! fn load() -> Result<String, std::io::Error> {
//!     Err(std::io::Error::other("connection refused"))
//! }
//!
//! let problem = load().map_err(|e| Problem::internal().with_cause(e)).unwrap_err();
//! let body = serde_json::to_string(&problem)?;
//! assert!(!body.contains("refused"), "the cause is not sent");
//! assert_eq!(
//!     problem.to_string(),
//!     "500 internal: Something went wrong on our side. (cause: connection refused)"
//! );
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! # Field errors
//!
//! When a request is wrong in several fields at once, say so in one
//! problem: each [`FieldError`] names a field with a JSON Pointer, says
//! what is wrong, and may carry a code of its own.
//!
//! ```
//! use sokkel_problems::{FieldError, Problem};
//!
//! let problem = Problem::unprocessable("invalid", "Two fields need a look.").with_errors([
//!     FieldError::new("#/email", "Not an email address.").with_code("bad_email"),
//!     FieldError::new("#/name", "A name is 1 to 80 characters."),
//! ]);
//! let body = serde_json::to_value(&problem)?;
//! assert_eq!(body["errors"][0]["pointer"], "#/email");
//! assert_eq!(body["errors"][1].get("code"), None);
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! # Your own errors
//!
//! Map a domain's errors to problems in one place, with `From`, so `?`
//! and `into` do the rest and every status and code is listed once. The words can
//! stay with the rule (the error's `Display`) while the status stays with
//! HTTP.
//!
//! ```
//! use http::StatusCode;
//! use sokkel_problems::{Problem, Result};
//!
//! #[derive(Debug)]
//! enum SignUpError { EmailTaken, WeakPassword, Store(std::io::Error) }
//!
//! impl From<SignUpError> for Problem {
//!     fn from(e: SignUpError) -> Problem {
//!         match e {
//!             SignUpError::EmailTaken => Problem::conflict("email_taken", "That email already has an account."),
//!             SignUpError::WeakPassword => Problem::bad_request("weak_password", "A password is at least 10 characters."),
//!             SignUpError::Store(e) => Problem::internal().with_cause(e),
//!         }
//!     }
//! }
//!
//! fn sign_up(password: &str) -> Result<()> {
//!     if password.len() < 10 {
//!         return Err(SignUpError::WeakPassword.into());
//!     }
//!     Ok(())
//! }
//!
//! assert_eq!(sign_up("short").unwrap_err().status(), StatusCode::BAD_REQUEST);
//! ```
//!
//! An application that needs `From` conversions for types it does not own
//! (a database driver's error, say) wraps `Problem` in a type of its own,
//! implements `IntoResponse` by handing over the inner problem, and keeps
//! its conversions there.
//!
//! # Request extractors
//!
//! axum answers a body, query or path it cannot read with plain text.
//! `Problem` converts from `JsonRejection`, `QueryRejection` and
//! `PathRejection`, so extractors that use it as their rejection answer
//! with a problem too: `400 bad_request` (or `415`, `422` as axum
//! decides) with axum's explanation as the detail.
//!
//! ```
//! use axum::extract::{FromRequest, Json};
//! use sokkel_problems::Problem;
//!
//! /// A JSON body whose rejection is a problem.
//! #[derive(FromRequest)]
//! #[from_request(via(Json), rejection(Problem))]
//! struct Body<T>(T);
//! ```
//!
//! # OpenAPI
//!
//! With the `utoipa` feature, `Problem` implements `utoipa::ToSchema` (as
//! the schema `Problem`, with `FieldError`), for `body = Problem` in
//! `#[utoipa::path]` responses. `openapi::problem_responses` then marks
//! those responses as `application/problem+json` in the finished document.
//!
//! # Clients
//!
//! `Problem` deserializes too, for Rust clients and tests: a body read
//! back gives the same status, code, detail and fields. A client in
//! another language reads `code` to decide and `detail` to show.
//!
//! ```
//! use sokkel_problems::Problem;
//!
//! let sent = Problem::gone("link_expired", "The download link has expired.").with_instance("/downloads/7");
//! let read: Problem = serde_json::from_str(&serde_json::to_string(&sent)?)?;
//! assert_eq!((read.status(), read.code(), read.instance()), (sent.status(), "link_expired", Some("/downloads/7")));
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! # Features
//!
//! - `axum` (default): `IntoResponse` and the conversions from axum's
//!   rejections. Brings `axum` and `serde_json`.
//! - `utoipa`: the OpenAPI schema and `openapi::problem_responses`.
//!
//! Without features the crate depends on `http` (for `StatusCode`),
//! `serde` and `tracing` (for logging server errors), and a problem
//! serializes with any serde format.
//!
//! Not included: content negotiation (problems are always JSON), problem
//! extension members beyond `code` and `errors`, and translation (clients
//! translate codes).

#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::doc_markdown
)]

mod problem;
#[cfg(feature = "axum")]
mod response;

#[cfg(feature = "utoipa")]
pub mod openapi;

pub use problem::{ABOUT_BLANK, FieldError, Problem};

/// The content type a problem is sent with, as RFC 9457 registers it.
///
/// ```
/// assert_eq!(sokkel_problems::CONTENT_TYPE, "application/problem+json");
/// ```
pub const CONTENT_TYPE: &str = "application/problem+json";

/// The result of a handler: its answer, or a [`Problem`].
///
/// ```
/// use sokkel_problems::{Problem, Result};
///
/// fn find(id: u64) -> Result<&'static str> {
///     if id == 1 { Ok("found") } else { Err(Problem::not_found("No such thing.")) }
/// }
/// assert_eq!(find(2).unwrap_err().code(), "not_found");
/// ```
pub type Result<T, E = Problem> = std::result::Result<T, E>;
