//! The HTTP layer over a real axum router, read back from the SDK's
//! in-memory exporters: metric names and attributes, span names, failed
//! answers and a caller's trace continued.

// Tests may unwrap and panic: a panic is how a test fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use opentelemetry::metrics::MeterProvider as _;
use opentelemetry::trace::{SpanKind, Status, TracerProvider as _};
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use sokkel_telemetry::http::{HttpLayer, HttpMetrics};
use tower::ServiceExt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{EnvFilter, Layer as _};

/// One test at a time. `tracing` keeps, per call site, whether any
/// subscriber wants its spans, worked out from the subscribers alive at
/// the time; a test that sets its own subscriber while another runs can
/// find a span's call site already marked unwanted and see no spans.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn app(metrics: HttpMetrics) -> Router {
    Router::new()
        .route("/items/{id}", get(|| async { "an item" }))
        .route(
            "/broken",
            get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
        )
        .route("/refused", get(|| async { StatusCode::BAD_REQUEST }))
        .layer(HttpLayer::new(metrics))
}

async fn call(app: &Router, path: &str, headers: &[(&str, &str)]) -> StatusCode {
    let mut request = Request::get(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    response.status()
}

/// Each histogram point of `http.server.request.duration`: its attributes
/// and its count.
fn durations(exporter: &InMemoryMetricExporter) -> Vec<(BTreeMap<String, String>, u64)> {
    let all = exporter.get_finished_metrics().unwrap();
    let mut out = Vec::new();
    for metric in all[all.len() - 1..]
        .iter()
        .flat_map(|r| r.scope_metrics())
        .flat_map(|s| s.metrics())
        .filter(|m| m.name() == "http.server.request.duration")
    {
        if let AggregatedMetrics::F64(MetricData::Histogram(h)) = metric.data() {
            for p in h.data_points() {
                let attributes = p
                    .attributes()
                    .map(|kv| (kv.key.to_string(), kv.value.to_string()))
                    .collect();
                out.push((attributes, p.count()));
            }
        }
    }
    out
}

#[tokio::test]
async fn requests_are_measured_by_route_template_and_status() {
    let _turn = TURN.lock().await;
    let exporter = InMemoryMetricExporter::default();
    let provider = SdkMeterProvider::builder()
        .with_reader(PeriodicReader::builder(exporter.clone()).build())
        .build();
    let app = app(HttpMetrics::new(&provider.meter("test")));

    assert_eq!(call(&app, "/items/1", &[]).await, StatusCode::OK);
    assert_eq!(call(&app, "/items/2", &[]).await, StatusCode::OK);
    assert_eq!(
        call(&app, "/broken", &[]).await,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(call(&app, "/nowhere", &[]).await, StatusCode::NOT_FOUND);
    provider.force_flush().unwrap();

    let points = durations(&exporter);
    let find = |route: Option<&str>, status: &str| {
        points
            .iter()
            .find(|(a, _)| {
                a.get("http.route").map(String::as_str) == route
                    && a["http.response.status_code"] == status
            })
            .unwrap_or_else(|| panic!("no point for {route:?} {status}: {points:?}"))
    };
    let (items, count) = find(Some("/items/{id}"), "200");
    assert_eq!(*count, 2, "both items share the template");
    assert_eq!(items["http.request.method"], "GET");
    assert_eq!(items["url.scheme"], "http");
    assert!(!items.contains_key("error.type"));
    let (broken, _) = find(Some("/broken"), "500");
    assert_eq!(broken["error.type"], "500");
    // A path no route takes has no route, so it cannot make new series.
    find(None, "404");
}

#[test]
fn spans_are_named_by_route_failed_on_5xx_and_continue_a_callers_trace() {
    let _turn = TURN.blocking_lock();
    opentelemetry::global::set_text_map_propagator(TraceContextPropagator::new());
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    // Filtered as a program's export is: its own targets only, and the
    // HTTP layer's spans let through all the same.
    let filter = sokkel_telemetry::Config::new("example")
        .with_export_filter("warn,example=info")
        .export_directives();
    let subscriber = tracing_subscriber::registry().with(
        tracing_opentelemetry::layer()
            .with_tracer(provider.tracer("test"))
            .with_filter(EnvFilter::new(filter)),
    );
    let _default = tracing::subscriber::set_default(subscriber);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let app = app(HttpMetrics::new(&opentelemetry::global::meter("test")));
    let caller = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
    runtime.block_on(async {
        call(&app, "/items/7", &[("traceparent", caller)]).await;
        call(&app, "/broken", &[]).await;
        call(&app, "/refused", &[]).await;
    });
    provider.force_flush().unwrap();

    let spans = exporter.get_finished_spans().unwrap();
    let named = |name: &str| {
        spans.iter().find(|s| s.name == name).unwrap_or_else(|| {
            panic!(
                "no span {name}: {:?}",
                spans.iter().map(|s| &s.name).collect::<Vec<_>>()
            )
        })
    };
    let item = named("GET /items/{id}");
    assert_eq!(item.span_kind, SpanKind::Server);
    assert_eq!(
        item.span_context.trace_id().to_string(),
        "0af7651916cd43dd8448eb211c80319c",
        "the caller's trace is continued"
    );
    assert_eq!(item.parent_span_id.to_string(), "b7ad6b7169203331");
    let attribute = |span: &opentelemetry_sdk::trace::SpanData, key: &str| {
        span.attributes
            .iter()
            .find(|kv| kv.key.as_str() == key)
            .map(|kv| kv.value.to_string())
    };
    assert_eq!(
        attribute(item, "http.route").as_deref(),
        Some("/items/{id}")
    );
    assert_eq!(attribute(item, "url.path").as_deref(), Some("/items/7"));
    assert_eq!(
        attribute(item, "http.response.status_code").as_deref(),
        Some("200")
    );

    let broken = named("GET /broken");
    assert!(
        matches!(broken.status, Status::Error { .. }),
        "{:?}",
        broken.status
    );
    assert_eq!(attribute(broken, "error.type").as_deref(), Some("500"));
    assert_ne!(
        broken.span_context.trace_id().to_string(),
        "0af7651916cd43dd8448eb211c80319c",
        "no traceparent: a trace of its own"
    );

    let refused = named("GET /refused");
    assert!(
        !matches!(refused.status, Status::Error { .. }),
        "a 4xx is the caller's mistake"
    );
}

#[test]
fn background_work_is_linked_to_the_request_that_started_it() {
    let _turn = TURN.blocking_lock();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let subscriber = tracing_subscriber::registry()
        .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test")));
    let _default = tracing::subscriber::set_default(subscriber);

    let request = tracing::info_span!("request");
    let work = request
        .in_scope(|| sokkel_telemetry::link_to_current(tracing::info_span!(parent: None, "work")));
    drop(work);
    drop(request);
    provider.force_flush().unwrap();

    let spans = exporter.get_finished_spans().unwrap();
    let request = spans.iter().find(|s| s.name == "request").unwrap();
    let work = spans.iter().find(|s| s.name == "work").unwrap();
    assert_ne!(
        work.span_context.trace_id(),
        request.span_context.trace_id(),
        "the work starts a trace of its own"
    );
    assert!(
        work.links
            .iter()
            .any(|l| l.span_context.span_id() == request.span_context.span_id()),
        "and links to the request's: {:?}",
        work.links
    );
}
