# sokkel-telemetry

Logs, traces and metrics for a Rust service, set up in one call: a log on
standard error always, and OpenTelemetry's traces, metrics and logs sent
over OTLP (HTTP with protobuf) when an endpoint is set. Where telemetry goes
is configured by OpenTelemetry's standard `OTEL_*` variables, which the SDK
reads itself; the program says only who it is and what to filter.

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
| `OTEL_EXPORTER_OTLP_ENDPOINT` | Where to send. Setting it turns export on. |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` and its kin | One signal's endpoint; only that signal is exported. |
| `OTEL_EXPORTER_OTLP_HEADERS` | Headers for each export, such as a backend's key. |
| `OTEL_SERVICE_NAME`, `OTEL_RESOURCE_ATTRIBUTES` | Win over the program's name and attributes. |
| `OTEL_TRACES_SAMPLER`, `OTEL_METRIC_EXPORT_INTERVAL`, `OTEL_BSP_*`, `OTEL_BLRP_*` | Sampling, and how often and how much is sent. |
| `OTEL_TRACES_EXPORTER`, `OTEL_METRICS_EXPORTER`, `OTEL_LOGS_EXPORTER` | `none` turns that signal off. |
| `OTEL_SDK_DISABLED` | `true` turns everything off. |

When it exports, `init` installs the global tracer and meter providers, the
W3C trace-context propagator, and a bridge that sends `tracing` events as
OpenTelemetry logs carrying their trace and span. The exporter's own HTTP
client and the SDK are never exported, so sending telemetry does not make
more of it.

## What the program says

`Config` holds the service's name (its `service.name` unless
`OTEL_SERVICE_NAME` says otherwise, and its tracer's name), its version,
resource attributes of its own, and two filters in `RUST_LOG`'s syntax:
what the log on standard error shows, and what goes out over OTLP. Each
filter has a default the program picks and a value its settings may give;
an empty value means the default, and a value that does not parse is warned
of and the default used. The crate's own spans (the HTTP layer's, target
`sokkel_telemetry`) pass both filters at `info` unless a filter names that
target itself. A problem never stops the program from starting.

## HTTP servers

With the `axum` feature, `http::HttpLayer` gives each request a server span
after OpenTelemetry's HTTP semantic conventions:

```rust
use axum::Router;
use axum::routing::get;
use sokkel_telemetry::http::{HttpLayer, HttpMetrics};

let metrics = HttpMetrics::new(&opentelemetry::global::meter("billing"));
let app: Router = Router::new()
    .route("/invoices/{id}", get(|| async { "an invoice" }))
    .layer(HttpLayer::new(metrics));
```

- The span is named for the method and the route's template
  (`GET /invoices/{id}`), never the path sent.
- It carries `http.request.method`, `http.route`, `url.path` and
  `http.response.status_code`.
- A request with a W3C `traceparent` continues the caller's trace.
- A 5xx answer marks the span failed, with `error.type`; a 4xx does not.
- `http.server.request.duration` and `http.server.active_requests` are
  recorded with the method, the status, the route and `url.scheme`. A
  non-standard method is `_OTHER`, so clients cannot create series.

## Background work

Work a request starts but does not wait for gets a trace of its own, linked
to the request's, so the request's trace ends when the request does:

```rust,ignore
sokkel_telemetry::spawn_linked(
    tracing::info_span!(parent: None, "report.build"),
    async move { build_report().await },
);
```

`link_to_current` does the linking alone, for work spawned another way.

## Testing

Pass a meter from a provider with the SDK's `InMemoryMetricExporter` where
the program would use the global one (`HttpMetrics::new(&meter)`), and read
what was recorded; tests running side by side then never count each other's
requests. `tests/http.rs` does this for the HTTP layer, and reads spans from
an `InMemorySpanExporter`.

## Examples

| Example | Shows |
|---|---|
| `export` | A short job that logs, traces and counts; it prints, or exports when `OTEL_EXPORTER_OTLP_ENDPOINT` is set: `cargo run -p sokkel-telemetry --example export` |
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
