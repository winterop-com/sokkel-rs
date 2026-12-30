//! Errors as the API sends them: a status, a stable code an app can branch
//! on, and a message for people, as an RFC 9457 problem
//! (`sokkel-problems`).
//!
//! This file is the error table: every refusal the use cases can give,
//! with its HTTP status and stable code, in one place. The domain's
//! message is the message sent, so the words live with the rule and the
//! status lives with HTTP. `docs/api.md` lists every code.

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

use app_name_domain::NoteError;
use app_name_domain::use_cases::Failure;

/// The body of every error response: an RFC 9457 problem with its stable
/// `code`, as `sokkel-problems` sends it.
pub use sokkel_problems::Problem;

/// An error response: what a handler answers when it cannot do what was
/// asked. A [`Problem`], wrapped so the conversions from the domain's
/// failures and the database's errors can live here, with how long to
/// wait for a refusal that passes.
#[derive(Debug)]
pub struct ApiError {
    /// What is sent.
    pub problem: Problem,
    /// `Retry-After`, in seconds, for a refusal that passes with time.
    pub retry_after: Option<u64>,
}

/// The result of a handler.
pub type ApiResult<T> = Result<T, ApiError>;

impl From<Problem> for ApiError {
    fn from(problem: Problem) -> ApiError {
        ApiError {
            problem,
            retry_after: None,
        }
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> ApiError {
        Problem::internal().with_cause(e).into()
    }
}

impl From<NoteError> for ApiError {
    fn from(e: NoteError) -> ApiError {
        let code = match e {
            NoteError::BadTitle => "bad_title",
            NoteError::TooLong => "too_long",
            NoteError::BadCharacter => "bad_character",
        };
        Problem::bad_request(code, e.to_string()).into()
    }
}

impl From<Failure> for ApiError {
    fn from(f: Failure) -> ApiError {
        match f {
            Failure::Refused(e) => e.into(),
            Failure::Store(e) => Problem::internal().with_cause(e).into(),
        }
    }
}

/// The refusals of `sokkel-accounts`, with their own codes (`bad_email`,
/// `weak_password`, `email_taken`, `bad_credentials`, `locked_out`), and
/// `Retry-After` for a lockout.
impl From<sokkel_accounts::postgres::Error> for ApiError {
    fn from(e: sokkel_accounts::postgres::Error) -> ApiError {
        use sokkel_accounts::postgres::Error;
        let retry_after = match &e {
            Error::LockedOut { retry_after } | Error::TooManyTries { retry_after } => {
                Some(retry_after.as_secs().max(1))
            }
            _ => None,
        };
        ApiError {
            problem: Problem::from(e),
            retry_after,
        }
    }
}

impl From<JsonRejection> for ApiError {
    fn from(r: JsonRejection) -> ApiError {
        Problem::bad_request("bad_request", r.body_text()).into()
    }
}

impl From<QueryRejection> for ApiError {
    fn from(r: QueryRejection) -> ApiError {
        Problem::bad_request("bad_request", r.body_text()).into()
    }
}

impl From<PathRejection> for ApiError {
    fn from(r: PathRejection) -> ApiError {
        Problem::bad_request("bad_request", r.body_text()).into()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = self.problem.into_response();
        if let Some(seconds) = self.retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

impl ApiError {
    /// The status sent.
    pub fn status(&self) -> StatusCode {
        self.problem.status()
    }
}
