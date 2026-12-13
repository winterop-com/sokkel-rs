# sokkel-problems

Errors for HTTP APIs in Rust, sent as
[RFC 9457](https://www.rfc-editor.org/rfc/rfc9457) problem details: a
status, a stable `code` a client branches on, and a message for people.
A handler returns a `Problem`; with axum it becomes an
`application/problem+json` response, a server error is logged with its
cause, and the cause never reaches the caller.

- [Quick start](#quick-start)
- [What is sent](#what-is-sent)
- [Constructors](#constructors)
- [Server errors and their causes](#server-errors-and-their-causes)
- [Field errors](#field-errors)
- [Your own errors](#your-own-errors)
- [Request extractors](#request-extractors)
- [OpenAPI](#openapi)
- [Clients](#clients)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Compared with other crates](#compared-with-other-crates)
- [Not included](#not-included)

The API documentation is a full guide, with a tested example for every
type and method.

## Quick start

```rust
use axum::{Router, extract::Path, routing::get};
use sokkel_problems::{Problem, Result};

async fn order(Path(id): Path<u64>) -> Result<String> {
    if id != 1 {
        return Err(Problem::not_found("No such order."));
    }
    Ok("one order".to_owned())
}

let app: Router = Router::new().route("/orders/{id}", get(order));
```

`GET /orders/2` answers `404` with `content-type: application/problem+json`:

```json
{
  "type": "about:blank",
  "title": "Not Found",
  "status": 404,
  "detail": "No such order.",
  "code": "not_found"
}
```

## What is sent

| Member | Meaning |
|---|---|
| `type` | A URI naming the kind of problem; `about:blank` unless set with `with_type` |
| `title` | A short summary: the status's reason phrase, unless set with `with_title` |
| `status` | The HTTP status, repeated in the body |
| `detail` | What went wrong, in words for people; may change wording at any time |
| `code` | Stable and machine-readable, such as `not_found`: what a client branches on |
| `instance` | A URI naming this occurrence; only when set with `with_instance` |
| `errors` | What is wrong with each field; only when there are some |

`code` and `errors` are extension members, which RFC 9457 allows. The
code is the contract: keep one status per code, list the codes where the
API is documented, and let clients show their own words for a code (in
the reader's language, say), falling back to `detail`.

## Constructors

| Constructor | Status | Code |
|---|---|---|
| `Problem::bad_request(code, detail)` | 400 | yours |
| `Problem::unauthorized()` | 401 | `unauthorized` |
| `Problem::forbidden()` | 403 | `forbidden` |
| `Problem::not_found(detail)` | 404 | `not_found` |
| `Problem::conflict(code, detail)` | 409 | yours |
| `Problem::gone(code, detail)` | 410 | yours |
| `Problem::unprocessable(code, detail)` | 422 | yours |
| `Problem::too_many_requests(code, detail)` | 429 | yours |
| `Problem::internal()` | 500 | `internal` |
| `Problem::unavailable()` | 503 | `unavailable` |
| `Problem::new(status, code, detail)` | any | yours |

Codes are `&'static str` or `String`. `sokkel_problems::Result<T>` is
`Result<T, Problem>`.

## Server errors and their causes

A server error tells the caller only that something went wrong.
`with_cause` keeps any error, or a `String`, with the problem: when a 5xx
problem becomes a response it is logged at error level through `tracing`
with its status, code, detail and cause, and the body holds none of the
cause. Client errors (4xx) are not logged. A problem made where it may
never be answered (in a background task, or converted from an error in
code that may drop it) is logged where it happens with `log_now`, and is
not logged again when answered. `Display` includes the cause, and
`Error::source` returns it.

```rust
use sokkel_problems::Problem;

let problem = Problem::internal().with_cause(std::io::Error::other("connection refused"));
assert!(!serde_json::to_string(&problem).unwrap().contains("refused"));
assert_eq!(
    problem.to_string(),
    "500 internal: Something went wrong on our side. (cause: connection refused)"
);
```

## Field errors

A request wrong in several fields gets one problem listing each, with a
JSON Pointer to the field and, if wanted, a code of its own:

```rust
use sokkel_problems::{FieldError, Problem};

let problem = Problem::unprocessable("invalid", "Two fields need a look.").with_errors([
    FieldError::new("#/email", "Not an email address.").with_code("bad_email"),
    FieldError::new("#/name", "A name is 1 to 80 characters."),
]);
```

```json
{
  "type": "about:blank",
  "title": "Unprocessable Entity",
  "status": 422,
  "detail": "Two fields need a look.",
  "code": "invalid",
  "errors": [
    { "pointer": "#/email", "detail": "Not an email address.", "code": "bad_email" },
    { "pointer": "#/name", "detail": "A name is 1 to 80 characters." }
  ]
}
```

## Your own errors

Map a domain's errors to problems in one place with `From`, so `?` does
the rest and every status and code is listed once:

```rust
use sokkel_problems::Problem;

enum SignUpError { EmailTaken, WeakPassword, Store(std::io::Error) }

impl From<SignUpError> for Problem {
    fn from(e: SignUpError) -> Problem {
        match e {
            SignUpError::EmailTaken => Problem::conflict("email_taken", "That email already has an account."),
            SignUpError::WeakPassword => Problem::bad_request("weak_password", "A password is at least 10 characters."),
            SignUpError::Store(e) => Problem::internal().with_cause(e),
        }
    }
}
```

An application that needs `From` for types it does not own (a database
driver's error) wraps `Problem` in a newtype of its own, keeps those
conversions there, and implements `IntoResponse` by handing over the
inner problem:

```rust
use axum::response::{IntoResponse, Response};
use sokkel_problems::Problem;

pub struct AppError(pub Problem);

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> AppError {
        AppError(Problem::internal().with_cause(e))
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        self.0.into_response()
    }
}
```

## Request extractors

axum answers a body, query or path it cannot read with plain text.
`Problem` converts from `JsonRejection`, `QueryRejection` and
`PathRejection`, so an extractor that names it as its rejection answers
with a problem: `400 bad_request` (or `415 unsupported_media_type`, `422
unprocessable` as axum decides), with axum's explanation as the detail.

```rust
use axum::extract::{FromRequest, Json};
use sokkel_problems::Problem;

#[derive(FromRequest)]
#[from_request(via(Json), rejection(Problem))]
struct Body<T>(T);
```

## OpenAPI

With the `utoipa` feature, `Problem` implements `ToSchema` (the schema
`Problem`, with `FieldError`), for `body = Problem` in `#[utoipa::path]`
responses. `openapi::problem_responses(&mut api)` then marks those
responses `application/problem+json` in the finished document, since
utoipa lists bodies as `application/json` unless told otherwise on each.

## Clients

`Problem` deserializes too, for Rust clients and tests. A client in
another language reads `code` to decide and `detail` to show:

```ts
const problem = await response.json()
if (problem.code === 'email_taken') showSignIn()
else showError(problem.detail)
```

## Examples

Runnable programs in [`examples/`](examples):

| Example | Shows |
|---|---|
| `service` | Handlers failing with problems: a domain error mapped once, unreadable bodies, field errors, a server error's cause kept out; `cargo run --example service` |
| `openapi` | An OpenAPI document with the `Problem` schema and problem responses; `cargo run --example openapi --features utoipa` |

## Features and dependencies

- `axum` (default): `IntoResponse` and conversions from axum's
  rejections. Brings `axum` and `serde_json`.
- `utoipa`: the OpenAPI schema and `openapi::problem_responses`.

Without features the crate depends on `http` (for `StatusCode`), `serde`
and `tracing` (server errors are logged through it).

## Compared with other crates

[http-api-problem](https://docs.rs/http-api-problem) and
[problem_details](https://docs.rs/problem_details) are general RFC 9457
(and 7807) implementations, with arbitrary extension members and
integrations for several frameworks. This crate is narrower and holds a
convention: a stable `code` on every problem, field errors as a typed
list, a cause that is logged and never sent, and a body documented for
OpenAPI.

## Not included

Content negotiation (problems are always JSON), extension members beyond
`code` and `errors`, and translation: clients translate codes.
