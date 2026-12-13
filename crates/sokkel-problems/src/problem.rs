//! The problem itself: what went wrong, for the caller and for the log.

use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use http::StatusCode;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The `type` of a problem that names no type of its own: by RFC 9457,
/// the status then says what kind of problem it is, and the stable `code`
/// says which.
///
/// ```
/// use sokkel_problems::{ABOUT_BLANK, Problem};
///
/// assert_eq!(Problem::internal().type_uri(), ABOUT_BLANK);
/// ```
pub const ABOUT_BLANK: &str = "about:blank";

/// The cause kept with a problem: logged, never sent.
type Cause = Arc<dyn Error + Send + Sync + 'static>;

/// An error an HTTP API answers with: a status, a stable code a client
/// branches on, and a message for people, sent as an RFC 9457 problem.
///
/// The body is `application/problem+json`:
///
/// ```json
/// {
///   "type": "about:blank",
///   "title": "Conflict",
///   "status": 409,
///   "detail": "That email already has an account.",
///   "code": "email_taken"
/// }
/// ```
///
/// - `code` is the contract: stable, machine-readable, one status per
///   code. A client branches on it and may show its own words for it.
/// - `detail` is for people, may name a field or a count, and may change
///   wording at any time.
/// - `type`, `title` and `status` are RFC 9457's: `type` is
///   [`ABOUT_BLANK`] unless set with [`Problem::with_type`], and `title` is
///   then the status's reason phrase.
/// - `errors` lists what is wrong with each field, when there is more
///   than one thing ([`Problem::with_field_error`]); `instance` names
///   this occurrence ([`Problem::with_instance`]). Both are left out when
///   unset.
///
/// A cause ([`Problem::with_cause`]) is kept for the log and never sent: a
/// server error is logged with it when the problem becomes a response, and
/// the caller reads only the problem's own words.
///
/// ```
/// use http::StatusCode;
/// use sokkel_problems::Problem;
///
/// let problem = Problem::conflict("email_taken", "That email already has an account.");
/// assert_eq!(problem.status(), StatusCode::CONFLICT);
/// assert_eq!(problem.code(), "email_taken");
/// assert_eq!(problem.title(), "Conflict");
/// assert_eq!(
///     serde_json::to_value(&problem)?,
///     serde_json::json!({
///         "type": "about:blank",
///         "title": "Conflict",
///         "status": 409,
///         "detail": "That email already has an account.",
///         "code": "email_taken",
///     })
/// );
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct Problem {
    status: StatusCode,
    code: Cow<'static, str>,
    detail: String,
    /// The rest, boxed: most problems have none of it, and a small
    /// problem keeps `Result<T, Problem>` small.
    more: Option<Box<More>>,
}

/// The members most problems leave unset, and the cause.
#[derive(Clone, Debug, Default)]
struct More {
    title: Option<Cow<'static, str>>,
    type_uri: Option<String>,
    instance: Option<String>,
    errors: Vec<FieldError>,
    cause: Option<Cause>,
    /// Logged already, by `log_now`: not to be logged again.
    logged: bool,
}

/// What is wrong with one field of a request, in a problem's `errors`.
///
/// `pointer` is a JSON Pointer (RFC 6901) into the request body, written
/// as a URI fragment as RFC 9457's own example does: `#/email`,
/// `#/items/2/quantity`. A field outside the body (a query parameter, a
/// header) may be named however the API documents it.
///
/// ```
/// use sokkel_problems::FieldError;
///
/// let error = FieldError::new("#/email", "Not an email address.").with_code("bad_email");
/// assert_eq!(
///     serde_json::to_value(&error)?,
///     serde_json::json!({"pointer": "#/email", "detail": "Not an email address.", "code": "bad_email"})
/// );
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "utoipa",
    derive(utoipa::ToSchema),
    schema(description = "What is wrong with one field of the request.")
)]
pub struct FieldError {
    /// Where the field is: a JSON Pointer into the request body, such as `#/email`.
    pub pointer: String,
    /// What is wrong with it, in words for people.
    pub detail: String,
    /// A stable code for what is wrong, such as `bad_email`, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "utoipa", schema(nullable = false))]
    pub code: Option<String>,
}

impl FieldError {
    /// What is wrong with the field at `pointer`.
    ///
    /// ```
    /// use sokkel_problems::FieldError;
    ///
    /// let error = FieldError::new("#/name", "A name is 1 to 80 characters.");
    /// assert_eq!(error.pointer, "#/name");
    /// assert_eq!(error.code, None);
    /// ```
    pub fn new(pointer: impl Into<String>, detail: impl Into<String>) -> FieldError {
        FieldError {
            pointer: pointer.into(),
            detail: detail.into(),
            code: None,
        }
    }

    /// The same, with a stable code a client can branch on or translate.
    ///
    /// ```
    /// use sokkel_problems::FieldError;
    ///
    /// let error = FieldError::new("#/name", "Too long.").with_code("bad_name");
    /// assert_eq!(error.code.as_deref(), Some("bad_name"));
    /// ```
    pub fn with_code(mut self, code: impl Into<String>) -> FieldError {
        self.code = Some(code.into());
        self
    }
}

impl Problem {
    /// A problem with this status, stable code and message for people.
    ///
    /// ```
    /// use http::StatusCode;
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::new(StatusCode::PAYMENT_REQUIRED, "card_declined", "The card was declined.");
    /// assert_eq!(problem.title(), "Payment Required");
    /// ```
    pub fn new(
        status: StatusCode,
        code: impl Into<Cow<'static, str>>,
        detail: impl Into<String>,
    ) -> Problem {
        Problem {
            status,
            code: code.into(),
            detail: detail.into(),
            more: None,
        }
    }

    /// 400: the request breaks a rule; `code` says which.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::bad_request("weak_password", "A password is at least 10 characters.");
    /// assert_eq!(problem.status().as_u16(), 400);
    /// ```
    pub fn bad_request(code: impl Into<Cow<'static, str>>, detail: impl Into<String>) -> Problem {
        Problem::new(StatusCode::BAD_REQUEST, code, detail)
    }

    /// 401 `unauthorized`: no one is signed in, or the credentials sent
    /// are no longer good.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::unauthorized().detail(), "Sign in first.");
    /// ```
    pub fn unauthorized() -> Problem {
        Problem::new(StatusCode::UNAUTHORIZED, "unauthorized", "Sign in first.")
    }

    /// 403 `forbidden`: the caller is known, and may not do this.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::forbidden().code(), "forbidden");
    /// ```
    pub fn forbidden() -> Problem {
        Problem::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Your account may not do that.",
        )
    }

    /// 404 `not_found`: no such thing, or not one the caller may see.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::not_found("No such order.");
    /// assert_eq!((problem.code(), problem.detail()), ("not_found", "No such order."));
    /// ```
    pub fn not_found(detail: impl Into<String>) -> Problem {
        Problem::new(StatusCode::NOT_FOUND, "not_found", detail)
    }

    /// 409: the request clashes with what is there now.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::conflict("stale", "Someone else changed it first.");
    /// assert_eq!(problem.status().as_u16(), 409);
    /// ```
    pub fn conflict(code: impl Into<Cow<'static, str>>, detail: impl Into<String>) -> Problem {
        Problem::new(StatusCode::CONFLICT, code, detail)
    }

    /// 410: what was asked for existed and is gone for good, such as an
    /// download link that expired.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::gone("link_expired", "The download link has expired.");
    /// assert_eq!(problem.status().as_u16(), 410);
    /// ```
    pub fn gone(code: impl Into<Cow<'static, str>>, detail: impl Into<String>) -> Problem {
        Problem::new(StatusCode::GONE, code, detail)
    }

    /// 422: the request was read, and what it asks is not valid; usually
    /// with an error per field.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::unprocessable("invalid", "Two fields are wrong.")
    ///     .with_field_error("#/email", "Not an email address.")
    ///     .with_field_error("#/age", "Must be a whole number.");
    /// assert_eq!(problem.errors().len(), 2);
    /// ```
    pub fn unprocessable(code: impl Into<Cow<'static, str>>, detail: impl Into<String>) -> Problem {
        Problem::new(StatusCode::UNPROCESSABLE_ENTITY, code, detail)
    }

    /// 429: too many requests of this kind; wait.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::too_many_requests("locked_out", "Too many wrong passwords. Wait a while.");
    /// assert_eq!(problem.status().as_u16(), 429);
    /// ```
    pub fn too_many_requests(
        code: impl Into<Cow<'static, str>>,
        detail: impl Into<String>,
    ) -> Problem {
        Problem::new(StatusCode::TOO_MANY_REQUESTS, code, detail)
    }

    /// 500 `internal`: the server failed. Say why with
    /// [`with_cause`](Problem::with_cause): the cause is logged, and the
    /// caller is told only that something went wrong.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::internal().with_cause("the database is away");
    /// assert_eq!(problem.detail(), "Something went wrong on our side.");
    /// assert_eq!(problem.cause().map(ToString::to_string), Some("the database is away".to_owned()));
    /// ```
    pub fn internal() -> Problem {
        Problem::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Something went wrong on our side.",
        )
    }

    /// 503 `unavailable`: the server cannot answer now (starting, stopping,
    /// a dependency away), and a retry later may work.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::unavailable().status().as_u16(), 503);
    /// ```
    pub fn unavailable() -> Problem {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "The service cannot answer right now. Try again shortly.",
        )
    }

    /// The same problem with `cause` kept as its source: logged with a
    /// server error, available through [`cause`](Problem::cause) and
    /// [`Error::source`], and never sent. Any error converts, and so does a
    /// `String` or a `&str`.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let io = std::io::Error::other("disk full");
    /// let problem = Problem::internal().with_cause(io);
    /// assert_eq!(problem.to_string(), "500 internal: Something went wrong on our side. (cause: disk full)");
    /// ```
    pub fn with_cause(
        mut self,
        cause: impl Into<Box<dyn Error + Send + Sync + 'static>>,
    ) -> Problem {
        self.more().cause = Some(Arc::from(cause.into()));
        self
    }

    /// The same problem with a `title` of its own, in place of the
    /// status's reason phrase. RFC 9457 asks that a title not change from
    /// one occurrence to the next, so set it with a [`type`](Problem::with_type).
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::bad_request("out_of_credit", "Your balance is 30, and this costs 50.")
    ///     .with_type("https://example.com/problems/out-of-credit")
    ///     .with_title("You do not have enough credit.");
    /// assert_eq!(problem.title(), "You do not have enough credit.");
    /// ```
    pub fn with_title(mut self, title: impl Into<Cow<'static, str>>) -> Problem {
        self.more().title = Some(title.into());
        self
    }

    /// The same problem with a `type`: a URI that names the kind of
    /// problem and, where it resolves, documents it.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::bad_request("out_of_credit", "Your balance is 30.")
    ///     .with_type("https://example.com/problems/out-of-credit");
    /// assert_eq!(problem.type_uri(), "https://example.com/problems/out-of-credit");
    /// ```
    pub fn with_type(mut self, type_uri: impl Into<String>) -> Problem {
        self.more().type_uri = Some(type_uri.into());
        self
    }

    /// The same problem with an `instance`: a URI naming this occurrence,
    /// such as the path that was asked for or an id to quote to support.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::not_found("No such order.").with_instance("/orders/42");
    /// assert_eq!(problem.instance(), Some("/orders/42"));
    /// ```
    pub fn with_instance(mut self, instance: impl Into<String>) -> Problem {
        self.more().instance = Some(instance.into());
        self
    }

    /// The same problem with one more field error.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::unprocessable("invalid", "The name is wrong.")
    ///     .with_field_error("#/name", "A name is 1 to 80 characters.");
    /// assert_eq!(problem.errors()[0].pointer, "#/name");
    /// ```
    pub fn with_field_error(
        self,
        pointer: impl Into<String>,
        detail: impl Into<String>,
    ) -> Problem {
        self.with_errors([FieldError::new(pointer, detail)])
    }

    /// The same problem with these field errors added.
    ///
    /// ```
    /// use sokkel_problems::{FieldError, Problem};
    ///
    /// let problem = Problem::unprocessable("invalid", "Check the marked fields.").with_errors([
    ///     FieldError::new("#/email", "Not an email address.").with_code("bad_email"),
    ///     FieldError::new("#/phone", "Not a phone number.").with_code("bad_phone"),
    /// ]);
    /// assert_eq!(problem.errors().len(), 2);
    /// ```
    pub fn with_errors(mut self, errors: impl IntoIterator<Item = FieldError>) -> Problem {
        self.more().errors.extend(errors);
        self
    }

    /// The optional members, made on first use.
    fn more(&mut self) -> &mut More {
        self.more.get_or_insert_with(Box::default)
    }

    /// The HTTP status.
    ///
    /// ```
    /// use http::StatusCode;
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::forbidden().status(), StatusCode::FORBIDDEN);
    /// ```
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The stable code a client branches on, such as `not_found`.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::not_found("No such order.").code(), "not_found");
    /// ```
    pub fn code(&self) -> &str {
        &self.code
    }

    /// What went wrong, in words for people.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::not_found("No such order.").detail(), "No such order.");
    /// ```
    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// The title: the one set with [`with_title`](Problem::with_title), or
    /// the status's reason phrase.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::unauthorized().title(), "Unauthorized");
    /// ```
    pub fn title(&self) -> &str {
        match self.more.as_ref().and_then(|m| m.title.as_ref()) {
            Some(title) => title,
            None => self.status.canonical_reason().unwrap_or("Error"),
        }
    }

    /// The type URI: the one set with [`with_type`](Problem::with_type), or
    /// [`ABOUT_BLANK`].
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::forbidden().type_uri(), "about:blank");
    /// ```
    pub fn type_uri(&self) -> &str {
        self.more
            .as_ref()
            .and_then(|m| m.type_uri.as_deref())
            .unwrap_or(ABOUT_BLANK)
    }

    /// The occurrence's URI, if one was set.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::forbidden().instance(), None);
    /// ```
    pub fn instance(&self) -> Option<&str> {
        self.more.as_ref().and_then(|m| m.instance.as_deref())
    }

    /// What is wrong with each field, if anything was said.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert!(Problem::forbidden().errors().is_empty());
    /// ```
    pub fn errors(&self) -> &[FieldError] {
        self.more.as_ref().map_or(&[], |m| &m.errors)
    }

    /// The cause kept for the log, if one was given.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert!(Problem::internal().cause().is_none());
    /// ```
    pub fn cause(&self) -> Option<&(dyn Error + Send + Sync + 'static)> {
        self.more.as_ref().and_then(|m| m.cause.as_deref())
    }

    /// The same problem, logged now if it is a server error, and not again
    /// when it becomes a response.
    ///
    /// A problem is logged when it is answered; one made where it may never
    /// be answered (in a background task, or converted from an error deep
    /// in code that may drop it) is logged here instead, where it happens,
    /// so it is not lost. Client errors are not logged.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem = Problem::internal().with_cause("the queue is full").log_now();
    /// assert!(problem.is_logged());
    /// assert!(!Problem::internal().is_logged());
    /// ```
    pub fn log_now(mut self) -> Problem {
        self.log_server_error();
        self
    }

    /// Whether this problem was logged already (see [`log_now`](Problem::log_now)),
    /// so answering it does not log it again.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert!(!Problem::forbidden().log_now().is_logged(), "a client error is not logged");
    /// ```
    pub fn is_logged(&self) -> bool {
        self.more.as_ref().is_some_and(|m| m.logged)
    }

    /// Log this, if it is a server error not logged yet, and remember that
    /// it was.
    pub(crate) fn log_server_error(&mut self) {
        if !self.is_server_error() || self.is_logged() {
            return;
        }
        if let Some(cause) = self.cause() {
            tracing::error!(
                status = self.status.as_u16(),
                code = self.code(),
                cause = %cause,
                "{}",
                self.detail
            );
        } else {
            tracing::error!(
                status = self.status.as_u16(),
                code = self.code(),
                "{}",
                self.detail
            );
        }
        self.more().logged = true;
    }

    /// Whether this is the server's failure (a 5xx status) rather than the
    /// caller's: logged when it becomes a response.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert!(Problem::internal().is_server_error());
    /// assert!(!Problem::forbidden().is_server_error());
    /// ```
    pub fn is_server_error(&self) -> bool {
        self.status.is_server_error()
    }
}

impl fmt::Display for Problem {
    /// The status, code and detail, and the cause if there is one: for
    /// logs, never for the caller.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// assert_eq!(Problem::not_found("No such order.").to_string(), "404 not_found: No such order.");
    /// ```
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {}", self.status.as_u16(), self.code, self.detail)?;
        if let Some(cause) = self.cause() {
            write!(f, " (cause: {cause})")?;
        }
        Ok(())
    }
}

impl Error for Problem {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause().map(|cause| cause as &(dyn Error + 'static))
    }
}

// A problem as it is sent: RFC 9457's members, then the extensions. Every
// member is written; reading takes RFC 9457's defaults for the optional ones.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "utoipa", schema(as = Problem))]
/// The body of every error response: a problem, as RFC 9457 describes.
struct Wire {
    /// A URI naming the kind of problem; `about:blank` when the status and `code` say it all.
    #[serde(rename = "type", default = "about_blank")]
    #[cfg_attr(feature = "utoipa", schema(required = true))]
    type_uri: String,
    /// A short summary of the kind of problem; the status's reason phrase for `about:blank`.
    #[serde(default)]
    #[cfg_attr(feature = "utoipa", schema(required = true))]
    title: String,
    /// The HTTP status, repeated.
    status: u16,
    /// What went wrong, in words for people. Show it; do not parse it.
    #[serde(default)]
    #[cfg_attr(feature = "utoipa", schema(required = true))]
    detail: String,
    /// Stable and machine-readable, such as `not_found`: what a client branches on.
    code: String,
    /// A URI naming this occurrence of the problem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "utoipa", schema(nullable = false))]
    instance: Option<String>,
    /// What is wrong with each field of the request, when the problem is in fields.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    errors: Vec<FieldError>,
}

fn about_blank() -> String {
    ABOUT_BLANK.to_owned()
}

impl Serialize for Problem {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Wire {
            type_uri: self.type_uri().to_owned(),
            title: self.title().to_owned(),
            status: self.status.as_u16(),
            detail: self.detail.clone(),
            code: self.code.clone().into_owned(),
            instance: self.instance().map(str::to_owned),
            errors: self.errors().to_vec(),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for Problem {
    /// Reads a problem back, as a client or a test does. A title equal to
    /// the status's reason phrase, and a type of `about:blank`, read as
    /// unset; the cause is never there to read.
    ///
    /// ```
    /// use sokkel_problems::Problem;
    ///
    /// let problem: Problem = serde_json::from_str(
    ///     r#"{"type":"about:blank","title":"Gone","status":410,"detail":"Expired.","code":"link_expired"}"#,
    /// )?;
    /// assert_eq!((problem.status().as_u16(), problem.code()), (410, "link_expired"));
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Problem, D::Error> {
        let wire = Wire::deserialize(d)?;
        let status = StatusCode::from_u16(wire.status).map_err(serde::de::Error::custom)?;
        let title = Some(wire.title)
            .filter(|t| !t.is_empty() && Some(t.as_str()) != status.canonical_reason())
            .map(Cow::Owned);
        Ok(Problem {
            status,
            code: Cow::Owned(wire.code),
            detail: wire.detail,
            more: Some(Box::new(More {
                title,
                type_uri: Some(wire.type_uri).filter(|t| t != ABOUT_BLANK),
                instance: wire.instance,
                errors: wire.errors,
                cause: None,
                logged: false,
            })),
        })
    }
}

#[cfg(feature = "utoipa")]
impl utoipa::PartialSchema for Problem {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        <Wire as utoipa::PartialSchema>::schema()
    }
}

#[cfg(feature = "utoipa")]
impl utoipa::ToSchema for Problem {
    fn name() -> Cow<'static, str> {
        Cow::Borrowed("Problem")
    }

    fn schemas(
        schemas: &mut Vec<(
            String,
            utoipa::openapi::RefOr<utoipa::openapi::schema::Schema>,
        )>,
    ) {
        <Wire as utoipa::ToSchema>::schemas(schemas);
    }
}
