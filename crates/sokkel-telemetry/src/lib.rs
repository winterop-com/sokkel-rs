//! Logs, traces and metrics for a Rust service, set up once: a log on
//! standard error always, and OpenTelemetry's traces, metrics and logs sent
//! over OTLP when an endpoint is set.
//!
//! - [Quick start](#quick-start)
//! - [Turning export on](#turning-export-on)
//! - [What the program says](#what-the-program-says)
//! - [Spans and logs](#spans-and-logs)
//! - [Metrics](#metrics)
//! - [HTTP servers](#http-servers)
//! - [Background work](#background-work)
//! - [Stopping](#stopping)
//! - [Testing](#testing)
//! - [Features](#features)
//!
//! Runnable programs are in the crate's `examples/` directory: `export`
//! (`cargo run --example export`) and `http_spans`.
//!
//! # Quick start
//!
//! ```no_run
//! use sokkel_telemetry::Config;
//!
//! fn main() {
//!     // First thing: the log, and export when the environment asks for it.
//!     let telemetry = sokkel_telemetry::init(
//!         Config::new("billing")
//!             .with_version(env!("CARGO_PKG_VERSION"))
//!             .with_attribute("deployment.environment.name", "staging")
//!             .with_default_log_filter("billing=info,warn"),
//!     );
//!
//!     tracing::info!("started");
//!     let invoices = opentelemetry::global::meter("billing").u64_counter("billing.invoices").build();
//!     invoices.add(1, &[]);
//!
//!     // Last thing: send what is still queued.
//!     telemetry.shutdown();
//! }
//! ```
//!
//! # Turning export on
//!
//! Where telemetry goes is configured only by OpenTelemetry's standard
//! environment variables, which the SDK reads itself, so anyone who runs
//! OpenTelemetry already knows them:
//!
//! | Variable | What it does |
//! |---|---|
//! | `OTEL_EXPORTER_OTLP_ENDPOINT` | Where to send, such as `http://127.0.0.1:4318`. Setting it turns export on. |
//! | `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`, `..._METRICS_ENDPOINT`, `..._LOGS_ENDPOINT` | One signal's endpoint; setting only one exports only that signal. |
//! | `OTEL_EXPORTER_OTLP_HEADERS` (and per signal) | Headers sent with each export, such as a backend's key. |
//! | `OTEL_SERVICE_NAME`, `OTEL_RESOURCE_ATTRIBUTES` | The service's name and more attributes; they win over the program's own. |
//! | `OTEL_TRACES_SAMPLER`, `OTEL_TRACES_SAMPLER_ARG` | Which traces to keep. |
//! | `OTEL_METRIC_EXPORT_INTERVAL` | How often metrics are sent, in milliseconds. |
//! | `OTEL_TRACES_EXPORTER`, `OTEL_METRICS_EXPORTER`, `OTEL_LOGS_EXPORTER` | `none` turns that signal off. |
//! | `OTEL_SDK_DISABLED` | `true` turns everything off. |
//!
//! Without an endpoint nothing is built: no exporter, no background
//! thread, nothing sent, so a laptop, the tests and CI pay nothing.
//! [`Signals::from_env`] is the rule. OTLP is sent over HTTP with
//! protobuf; a `OTEL_EXPORTER_OTLP_PROTOCOL` asking for another is warned
//! of.
//!
//! ```
//! use sokkel_telemetry::Signals;
//!
//! let env = |name: &str| match name {
//!     "OTEL_EXPORTER_OTLP_ENDPOINT" => Some("http://127.0.0.1:4318".to_owned()),
//!     "OTEL_LOGS_EXPORTER" => Some("none".to_owned()),
//!     _ => None,
//! };
//! assert_eq!(Signals::from_env(env), Signals { traces: true, metrics: true, logs: false });
//! ```
//!
//! # What the program says
//!
//! A [`Config`] holds what the program knows of itself: its name (the
//! `service.name` when `OTEL_SERVICE_NAME` does not say, and its tracer's
//! name), its version, resource attributes of its own (a deployment
//! environment, a region), and two filters in `RUST_LOG`'s syntax: what the
//! log on standard error shows, and what goes out over OTLP. Each filter
//! has a default the program chooses and a value its settings give; an
//! empty value means the default, and one that does not parse is warned of
//! and replaced by the default.
//!
//! ```
//! use opentelemetry::Key;
//! use sokkel_telemetry::{Config, resource};
//!
//! let config = Config::new("billing")
//!     .with_version("1.4.0")
//!     .with_attribute("deployment.environment.name", "production")
//!     .with_default_export_filter("warn,billing=info")
//!     .with_export_filter(""); // empty: the default
//! assert_eq!(config.export_filter(), "warn,billing=info");
//!
//! // The resource every signal carries.
//! let r = resource(&config);
//! # if std::env::var_os("OTEL_RESOURCE_ATTRIBUTES").is_none() {
//! assert_eq!(r.get(&Key::from_static_str("service.version")).unwrap().as_str(), "1.4.0");
//! # }
//! ```
//!
//! # Spans and logs
//!
//! Spans and events come from the `tracing` crate. A span's `otel.*`
//! fields shape the OpenTelemetry span: `otel.name` names it,
//! `otel.kind` gives its kind and `otel.status_code = "error"` marks it
//! failed. The log on standard error leaves those fields out.
//!
//! ```
//! let span = tracing::info_span!(
//!     "invoice.send",
//!     otel.name = "invoice.send",
//!     otel.status_code = tracing::field::Empty,
//!     invoice.lines = 3,
//! );
//! span.in_scope(|| tracing::info!("sent"));
//! span.record("otel.status_code", "error");
//! ```
//!
//! Events at or above the export filter go out as OpenTelemetry logs,
//! carrying the trace and span they were written in. The exporter's own
//! HTTP client and the SDK are never exported, so sending telemetry does
//! not make more of it.
//!
//! # Metrics
//!
//! [`init`] installs the global meter provider, so instruments are made
//! from `opentelemetry::global::meter`. Without an endpoint that meter is
//! the no-op one, and recording costs next to nothing. Make instruments
//! once, keep them, and keep attributes few and of few values: every
//! distinct set of attributes is a series a backend keeps.
//!
//! ```
//! let meter = opentelemetry::global::meter("billing");
//! let sent = meter.u64_counter("billing.invoices.sent").with_unit("{invoice}").build();
//! sent.add(1, &[opentelemetry::KeyValue::new("billing.currency", "EUR")]);
//! ```
//!
//! # HTTP servers
//!
//! With the `axum` feature (on by default), [`http::HttpLayer`] gives each
//! request a server span named by its route's template, continues a
//! caller's W3C `traceparent`, marks a 5xx answer failed, and records
//! `http.server.request.duration` and `http.server.active_requests`.
//!
//! ```
//! # #[cfg(feature = "axum")] {
//! use axum::Router;
//! use axum::routing::get;
//! use sokkel_telemetry::http::{HttpLayer, HttpMetrics};
//!
//! let metrics = HttpMetrics::new(&opentelemetry::global::meter("billing"));
//! let app: Router = Router::new()
//!     .route("/invoices/{id}", get(|| async { "an invoice" }))
//!     .layer(HttpLayer::new(metrics));
//! # }
//! ```
//!
//! # Background work
//!
//! Work a request starts and does not wait for gets a trace of its own,
//! linked to the request's: [`link_to_current`], or with the `tokio`
//! feature (on by default) [`spawn_linked`], which spawns it too.
//!
//! ```
//! # #[cfg(feature = "tokio")]
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() {
//! let task = sokkel_telemetry::spawn_linked(
//!     tracing::info_span!(parent: None, "report.build"),
//!     async { "built" },
//! );
//! assert_eq!(task.await.unwrap(), "built");
//! # }
//! # #[cfg(not(feature = "tokio"))]
//! # fn main() {}
//! ```
//!
//! # Stopping
//!
//! [`init`] returns a [`Telemetry`] guard. Dropping it, or calling
//! [`Telemetry::shutdown`], sends what is still queued and stops the
//! exporters' threads. Keep it in `main`; a process killed without
//! running it loses the last few seconds.
//!
//! # Testing
//!
//! Tests read metrics from the SDK's in-memory exporter, with a meter
//! provider of their own passed where the program would use the global
//! one, so tests running side by side do not count each other's work:
//!
//! ```
//! use opentelemetry::metrics::MeterProvider as _;
//! use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
//!
//! let exporter = InMemoryMetricExporter::default();
//! let provider = SdkMeterProvider::builder()
//!     .with_reader(PeriodicReader::builder(exporter.clone()).build())
//!     .build();
//! let counter = provider.meter("test").u64_counter("example.done").build();
//! counter.add(2, &[]);
//! provider.force_flush().unwrap();
//! let exported = exporter.get_finished_metrics().unwrap();
//! assert_eq!(exported[0].scope_metrics().next().unwrap().metrics().next().unwrap().name(), "example.done");
//! ```
//!
//! # Features
//!
//! | Feature | Default | What it adds |
//! |---|---|---|
//! | `axum` | yes | [`http`]: the HTTP server layer, for axum |
//! | `tokio` | yes | [`spawn_linked`] |
//!
//! Without them the crate needs neither axum nor Tokio.

#![warn(missing_docs)]

mod config;
#[cfg(feature = "axum")]
pub mod http;
mod link;
mod setup;
mod signals;

pub use config::{Config, DEFAULT_FILTER, OWN_TARGET};
pub use link::link_to_current;
#[cfg(feature = "tokio")]
pub use link::spawn_linked;
pub use setup::{NEVER_EXPORTED, Telemetry, init, resource};
pub use signals::Signals;
