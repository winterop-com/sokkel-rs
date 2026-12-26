//! A problem as an axum response, and problems from axum's rejections.

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use crate::{CONTENT_TYPE, Problem};

impl IntoResponse for Problem {
    /// The problem as `application/problem+json` with its status. A server
    /// error (5xx) is logged first, at error level through `tracing`, with
    /// its code, detail and cause. It is not logged if
    /// [`Problem::log_now`] already logged it. The response has nothing of
    /// the cause.
    ///
    /// ```
    /// use axum::response::IntoResponse;
    /// use sokkel_problems::Problem;
    ///
    /// let response = Problem::not_found("No such order.").into_response();
    /// assert_eq!(response.status().as_u16(), 404);
    /// assert_eq!(response.headers()["content-type"], "application/problem+json");
    /// ```
    fn into_response(mut self) -> Response {
        self.log_server_error();
        match serde_json::to_vec(&self) {
            Ok(body) => (
                self.status(),
                [(header::CONTENT_TYPE, HeaderValue::from_static(CONTENT_TYPE))],
                body,
            )
                .into_response(),
            // Serializing strings and numbers does not fail; should it, the
            // status still goes out.
            Err(_) => self.status().into_response(),
        }
    }
}

/// The stable code for a rejection's status.
fn rejection_code(status: StatusCode) -> &'static str {
    match status {
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "unsupported_media_type",
        StatusCode::UNPROCESSABLE_ENTITY => "unprocessable",
        StatusCode::PAYLOAD_TOO_LARGE => "too_large",
        s if s.is_server_error() => "internal",
        _ => "bad_request",
    }
}

/// A rejection as a problem with its status: its text is the detail when
/// the caller is at fault, and the cause otherwise.
fn from_rejection(status: StatusCode, text: String) -> Problem {
    if status.is_server_error() {
        Problem::internal().with_cause(text)
    } else {
        Problem::new(status, rejection_code(status), text)
    }
}

impl From<JsonRejection> for Problem {
    /// A body that could not be read. The detail says what is wrong:
    ///
    /// - `400 bad_request` for JSON that is malformed or of the wrong
    ///   shape
    /// - `415 unsupported_media_type` without a JSON content type
    /// - `422 unprocessable` for valid JSON that the type refuses
    ///
    /// ```
    /// use axum::extract::rejection::{JsonRejection, MissingJsonContentType};
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::from(JsonRejection::from(MissingJsonContentType::default()));
    /// assert_eq!((problem.status().as_u16(), problem.code()), (415, "unsupported_media_type"));
    /// ```
    fn from(rejection: JsonRejection) -> Problem {
        from_rejection(rejection.status(), rejection.body_text())
    }
}

impl From<QueryRejection> for Problem {
    /// A query string that could not be read: `400 bad_request`. The
    /// detail says what is wrong.
    ///
    /// ```
    /// use axum::extract::Query;
    /// use axum::http::Uri;
    /// use sokkel_problems::Problem;
    ///
    /// let uri: Uri = "/orders?page=first".parse()?;
    /// #[derive(serde::Deserialize)]
    /// struct Page { page: u32 }
    /// let Err(rejection) = Query::<Page>::try_from_uri(&uri) else { unreachable!() };
    /// assert_eq!(Problem::from(rejection).code(), "bad_request");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    fn from(rejection: QueryRejection) -> Problem {
        from_rejection(rejection.status(), rejection.body_text())
    }
}

impl From<PathRejection> for Problem {
    /// A path parameter that could not be read, such as a word in place of
    /// a number: `400 bad_request`. If the parameters of a route do not
    /// match its handler, it is a bug of the server: `500 internal`,
    /// logged.
    ///
    /// ```no_run
    /// use axum::{Router, extract::Path, routing::get};
    /// use sokkel_problems::Problem;
    ///
    /// async fn order(path: Result<Path<u64>, axum::extract::rejection::PathRejection>) -> Result<String, Problem> {
    ///     let Path(id) = path?;
    ///     Ok(format!("order {id}"))
    /// }
    /// let app: Router = Router::new().route("/orders/{id}", get(order));
    /// ```
    fn from(rejection: PathRejection) -> Problem {
        from_rejection(rejection.status(), rejection.body_text())
    }
}
