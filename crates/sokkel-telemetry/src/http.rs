//! The HTTP server side, for axum: a span and metrics for each request, by
//! OpenTelemetry's HTTP semantic conventions.
//!
//! Put [`HttpLayer`] on a `Router` with `Router::layer`, so that it sees
//! the route that each request matched:
//!
//! ```
//! use axum::Router;
//! use axum::routing::get;
//! use sokkel_telemetry::http::{HttpLayer, HttpMetrics};
//!
//! let meter = opentelemetry::global::meter("example");
//! let app: Router = Router::new()
//!     .route("/items/{id}", get(|| async { "an item" }))
//!     .layer(HttpLayer::new(HttpMetrics::new(&meter)));
//! ```
//!
//! For each request, it does these things:
//!
//! - It opens a server span with the name of the method and the route's
//!   template (`GET /items/{id}`). The name never has the path that was
//!   sent, so there are few names. If no route matches the path, the name
//!   is only the method.
//! - It gives the span `http.request.method`, `http.route`, `url.path` and
//!   `http.response.status_code`.
//! - It continues the caller's trace when the request has a W3C
//!   `traceparent` (with the propagator that [`init`](crate::init)
//!   installs). If not, the span is a child of the span that it runs in.
//! - It marks the span as failed, with `error.type`, on a 5xx answer. A
//!   4xx answer is the caller's mistake, and does not mark it.
//! - It records `http.server.request.duration` (seconds, a histogram) and
//!   `http.server.active_requests`, with the method, the status, the route
//!   and `url.scheme`. A method that is not a standard one is `_OTHER`, so
//!   a client cannot make new series.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;

use axum::extract::MatchedPath;
use axum::http::{HeaderMap, Method, Request, Response};
use opentelemetry::KeyValue;
use opentelemetry::global;
use opentelemetry::metrics::{Histogram, Meter, UpDownCounter};
use opentelemetry::propagation::Extractor;
use opentelemetry::trace::TraceContextExt as _;
use tower::{Layer, Service};
use tracing::Instrument;
use tracing::field::Empty;
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// The bucket boundaries for the durations of requests, in seconds, as the
/// HTTP semantic conventions advise.
pub const REQUEST_SECONDS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1.0, 2.5, 5.0, 7.5, 10.0,
];

/// The HTTP server's instruments, made once from a meter.
///
/// ```
/// use sokkel_telemetry::http::HttpMetrics;
///
/// // The global meter: OpenTelemetry's no-op one until `init` exports.
/// let metrics = HttpMetrics::new(&opentelemetry::global::meter("example"));
/// let again = metrics.clone(); // cheap: the instruments are shared
/// # drop(again);
/// ```
#[derive(Clone)]
pub struct HttpMetrics {
    instruments: Arc<Instruments>,
}

struct Instruments {
    duration: Histogram<f64>,
    active: UpDownCounter<i64>,
}

impl std::fmt::Debug for HttpMetrics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpMetrics").finish_non_exhaustive()
    }
}

impl HttpMetrics {
    /// `http.server.request.duration` and `http.server.active_requests`,
    /// made from `meter`. A test can give a meter of its own to read what
    /// was recorded. That meter comes from a provider with an in-memory
    /// exporter.
    ///
    /// ```
    /// use opentelemetry::metrics::MeterProvider as _;
    /// use opentelemetry_sdk::metrics::SdkMeterProvider;
    /// use sokkel_telemetry::http::HttpMetrics;
    ///
    /// let provider = SdkMeterProvider::builder().build();
    /// let metrics = HttpMetrics::new(&provider.meter("example"));
    /// # drop(metrics);
    /// ```
    pub fn new(meter: &Meter) -> Self {
        Self {
            instruments: Arc::new(Instruments {
                duration: meter
                    .f64_histogram("http.server.request.duration")
                    .with_unit("s")
                    .with_description("How long the server took to answer a request.")
                    .with_boundaries(REQUEST_SECONDS.to_vec())
                    .build(),
                active: meter
                    .i64_up_down_counter("http.server.active_requests")
                    .with_unit("{request}")
                    .with_description("Requests being answered now.")
                    .build(),
            }),
        }
    }
}

/// The tower layer that observes each request: a server span and the HTTP
/// metrics. Put it on a `Router` with `Router::layer`, after the routes,
/// so that it sees which route matched.
///
/// ```
/// use axum::Router;
/// use axum::routing::post;
/// use sokkel_telemetry::http::{HttpLayer, HttpMetrics};
///
/// let metrics = HttpMetrics::new(&opentelemetry::global::meter("example"));
/// let app: Router = Router::new()
///     .route("/orders", post(|| async { "placed" }))
///     .layer(HttpLayer::new(metrics));
/// ```
#[derive(Clone, Debug)]
pub struct HttpLayer {
    metrics: HttpMetrics,
}

impl HttpLayer {
    /// A layer that records with `metrics`.
    ///
    /// ```
    /// use sokkel_telemetry::http::{HttpLayer, HttpMetrics};
    ///
    /// let layer = HttpLayer::new(HttpMetrics::new(&opentelemetry::global::meter("example")));
    /// # drop(layer);
    /// ```
    pub fn new(metrics: HttpMetrics) -> Self {
        Self { metrics }
    }
}

impl<S> Layer<S> for HttpLayer {
    type Service = HttpService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        HttpService {
            inner,
            metrics: self.metrics.clone(),
        }
    }
}

/// The service that [`HttpLayer`] puts around each route. You do not make
/// it directly.
///
/// ```
/// use axum::Router;
/// use axum::routing::get;
/// use sokkel_telemetry::http::{HttpLayer, HttpMetrics};
///
/// // A Router with the layer holds an HttpService around each route.
/// let layer = HttpLayer::new(HttpMetrics::new(&opentelemetry::global::meter("example")));
/// let app: Router = Router::new().route("/", get(|| async { "hello" })).layer(layer);
/// # drop(app);
/// ```
#[derive(Clone, Debug)]
pub struct HttpService<S> {
    inner: S,
    metrics: HttpMetrics,
}

impl<S, B, R> Service<Request<B>> for HttpService<S>
where
    S: Service<Request<B>, Response = Response<R>> + Clone + Send + 'static,
    S::Future: Send + 'static,
    B: Send + 'static,
    R: 'static,
{
    type Response = Response<R>;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Response<R>, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: Request<B>) -> Self::Future {
        // The clone is the service made ready by poll_ready; the original
        // stays for the next call.
        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);
        let metrics = self.metrics.clone();
        Box::pin(observe(req, metrics, move |req| inner.call(req)))
    }
}

/// The standard HTTP methods, kept as they are in metrics; any other is
/// `_OTHER`, so a client cannot make up new series.
fn method_name(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::POST => "POST",
        Method::PUT => "PUT",
        Method::DELETE => "DELETE",
        Method::PATCH => "PATCH",
        Method::HEAD => "HEAD",
        Method::OPTIONS => "OPTIONS",
        Method::CONNECT => "CONNECT",
        Method::TRACE => "TRACE",
        _ => "_OTHER",
    }
}

/// Reads a W3C `traceparent` and `tracestate` from request headers.
struct Headers<'a>(&'a HeaderMap);

impl Extractor for Headers<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|v| v.to_str().ok())
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(axum::http::HeaderName::as_str).collect()
    }
}

/// Counts a request as active until it is answered or dropped.
struct Active {
    metrics: HttpMetrics,
    attributes: [KeyValue; 2],
}

impl Drop for Active {
    fn drop(&mut self) {
        self.metrics.instruments.active.add(-1, &self.attributes);
    }
}

async fn observe<B, R, E, F>(
    req: Request<B>,
    metrics: HttpMetrics,
    next: impl FnOnce(Request<B>) -> F,
) -> Result<Response<R>, E>
where
    F: Future<Output = Result<Response<R>, E>>,
{
    let started = Instant::now();
    let method = method_name(req.method());
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned());
    let name = match &route {
        Some(route) => format!("{method} {route}"),
        None => method.to_owned(),
    };
    let span = tracing::info_span!(
        "HTTP request",
        otel.name = name,
        otel.kind = "server",
        otel.status_code = Empty,
        http.request.method = method,
        http.route = route.as_deref(),
        url.path = req.uri().path(),
        http.response.status_code = Empty,
        error.r#type = Empty,
    );
    let parent =
        global::get_text_map_propagator(|propagator| propagator.extract(&Headers(req.headers())));
    // A caller's trace is joined only when it sent one: otherwise the span
    // stays under the span it runs in, such as a background task calling
    // the router in-process. (Without the OpenTelemetry layer there is
    // nothing to join, and setting it fails quietly.)
    if parent.span().span_context().is_valid() {
        let _ = span.set_parent(parent);
    }

    let active = [
        KeyValue::new("http.request.method", method),
        KeyValue::new("url.scheme", "http"),
    ];
    metrics.instruments.active.add(1, &active);
    let _active = Active {
        metrics: metrics.clone(),
        attributes: active,
    };

    let response = next(req).instrument(span.clone()).await?;

    let status = response.status();
    span.record("http.response.status_code", i64::from(status.as_u16()));
    let mut attributes = vec![
        KeyValue::new("http.request.method", method),
        KeyValue::new("http.response.status_code", i64::from(status.as_u16())),
        KeyValue::new("url.scheme", "http"),
    ];
    if let Some(route) = route {
        attributes.push(KeyValue::new("http.route", route));
    }
    if status.is_server_error() {
        span.record("otel.status_code", "error");
        span.record("error.type", status.as_str());
        attributes.push(KeyValue::new("error.type", status.as_str().to_owned()));
    }
    metrics
        .instruments
        .duration
        .record(started.elapsed().as_secs_f64(), &attributes);
    Ok(response)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn unknown_methods_are_one_value() {
        assert_eq!(method_name(&Method::GET), "GET");
        assert_eq!(method_name(&Method::from_bytes(b"BREW").unwrap()), "_OTHER");
    }
}
