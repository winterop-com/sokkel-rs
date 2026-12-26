# sokkel-telemetry

Logs, traces and metrics for a Rust service, set up in one call. There is always
a log on standard error. When an endpoint is set, the crate also sends
OpenTelemetry's traces, metrics and logs over OTLP (HTTP with protobuf).
OpenTelemetry's standard `OTEL_*` variables configure where telemetry goes, and
the SDK reads them itself. The program says only who it is and what to filter.

- [Quick start](#quick-start)
- [Turning export on](#turning-export-on)
- [What the program says](#what-the-program-says)
- [HTTP servers](#http-servers)
- [Background work](#background-work)
- [Testing](#testing)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Not included](#not-included)

The API documentation (`cargo doc -p sokkel-telemetry --open`) is the full
guide, with a tested example for every item.

## Quick start

```rust,no_run
use sokkel_telemetry::Config;

fn main() {
    let telemetry = sokkel_telemetry::init(
        Config::new("billing")
            .with_version(env!("CARGO_PKG_VERSION"))
            .with_attribute("deployment.environment.name", "staging")
            .with_default_log_filter("billing=info,warn")
            .with_default_export_filter("warn,billing=info"),
    );

    tracing::info!("started");

    // Sends what is still queued; dropping `telemetry` does the same.
    telemetry.shutdown();
}
```

## Turning export on

Nothing is exported, and nothing is built, until an endpoint is set:

```sh
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 ./billing
```

| Variable | What it does |
|---|---|
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Where to send. If it is set, export is on. |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` and similar | The endpoint of one signal; only that signal is exported. |
| `OTEL_EXPORTER_OTLP_HEADERS` | Headers for each export, such as a backend's key. |
| `OTEL_SERVICE_NAME`, `OTEL_RESOURCE_ATTRIBUTES` | Override the program's name and attributes. |
| `OTEL_TRACES_SAMPLER`, `OTEL_METRIC_EXPORT_INTERVAL`, `OTEL_BSP_*`, `OTEL_BLRP_*` | Sampling, and how often and how much is sent. |
| `OTEL_TRACES_EXPORTER`, `OTEL_METRICS_EXPORTER`, `OTEL_LOGS_EXPORTER` | `none` turns that signal off. |
| `OTEL_SDK_DISABLED` | `true` turns everything off. |

When it exports, `init` installs:

- the global tracer and meter providers
- the W3C trace-context propagator
- a bridge that sends `tracing` events as OpenTelemetry logs, with their trace
  and span

The exporter's own HTTP client and the SDK are never exported. Thus the export
of telemetry does not make more telemetry.

## What the program says

`Config` holds:

- the name of the service. This is its `service.name`, unless
  `OTEL_SERVICE_NAME` gives another, and the name of its tracer
- the version of the service
- resource attributes of its own
- two filters in `RUST_LOG`'s syntax: one for what the log on standard error
  shows, and one for what goes out over OTLP

Each filter has a default that the program picks, and a value that its settings
may give. An empty value means the default. If a value does not parse, the crate
gives a warning and uses the default. The crate's own spans (from the HTTP
layer, target `sokkel_telemetry`) pass both filters at `info`, unless a filter
names that target itself. A problem never stops the program from starting.

## HTTP servers

With the `axum` feature, `http::HttpLayer` gives each request a server span that
follows OpenTelemetry's HTTP semantic conventions:

```rust
use axum::Router;
use axum::routing::get;
use sokkel_telemetry::http::{HttpLayer, HttpMetrics};

let metrics = HttpMetrics::new(&opentelemetry::global::meter("billing"));
let app: Router = Router::new()
    .route("/invoices/{id}", get(|| async { "an invoice" }))
    .layer(HttpLayer::new(metrics));
```

- The name of the span is the method and the template of the route
  (`GET /invoices/{id}`), never the path sent.
- It carries `http.request.method`, `http.route`, `url.path` and
  `http.response.status_code`.
- A request with a W3C `traceparent` continues the caller's trace.
- A 5xx answer marks the span failed, with `error.type`; a 4xx does not.
- `http.server.request.duration` and `http.server.active_requests` are recorded
  with the method, the status, the route and `url.scheme`. A non-standard method
  is `_OTHER`, so clients cannot create series.

## Background work

Some work is started by a request, but the request does not wait for it. This
work gets a trace of its own, linked to the trace of the request. Thus the trace
of the request ends when the request does:

```rust,ignore
sokkel_telemetry::spawn_linked(
    tracing::info_span!(parent: None, "report.build"),
    async move { build_report().await },
);
```

`link_to_current` makes only the link, for work that is spawned another way.

## Testing

Where the program would use the global meter, pass a meter from a provider with
the SDK's `InMemoryMetricExporter` (`HttpMetrics::new(&meter)`). Then read what
was recorded. Tests that run at the same time then never count each other's
requests. `tests/http.rs` does this for the HTTP layer, and reads spans from an
`InMemorySpanExporter`.

## Examples

| Example | Shows |
|---|---|
| `export` | A short job that logs, traces and counts. It prints, or exports when `OTEL_EXPORTER_OTLP_ENDPOINT` is set: `cargo run -p sokkel-telemetry --example export` |
| `http_spans` | An axum server with the HTTP layer and linked background work: `cargo run -p sokkel-telemetry --example http_spans` |

Grafana's `grafana/otel-lgtm` image is a local collector with dashboards:
`docker run -p 3000:3000 -p 4318:4318 grafana/otel-lgtm`.

## Features and dependencies

| Feature | Default | Adds |
|---|---|---|
| `axum` | yes | `http`: the HTTP server layer (axum, tower) |
| `tokio` | yes | `spawn_linked` |

The core depends on the OpenTelemetry API, SDK and OTLP exporter,
`tracing`, `tracing-subscriber`, `tracing-opentelemetry` and the
OpenTelemetry appender for `tracing`.

## Not included

OTLP over gRPC, compression, browser telemetry, and exporters other than
OTLP. A program's own instruments stay in the program.
