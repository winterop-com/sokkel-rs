//! An axum server with a span and metrics per request, and background work
//! linked to the request that started it.
//!
//! ```sh
//! cargo run -p sokkel-telemetry --example http_spans
//! curl -s http://127.0.0.1:3080/items/7
//! curl -s -X POST http://127.0.0.1:3080/reports   # starts work in the background
//! curl -s http://127.0.0.1:3080/broken            # a 500: its span is marked failed
//! ```
//!
//! Set `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318` to send the
//! spans and the `http.server.*` metrics to a collector. Ctrl-C or
//! SIGTERM stops it.

use std::time::Duration;

use axum::Router;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::routing::{get, post};
use sokkel_telemetry::Config;
use sokkel_telemetry::http::{HttpLayer, HttpMetrics};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let telemetry = sokkel_telemetry::init(
        Config::new("http-spans-example")
            .with_version(env!("CARGO_PKG_VERSION"))
            .with_default_log_filter("http_spans=info,warn")
            .with_default_export_filter("http_spans=info,warn"),
    );

    let metrics = HttpMetrics::new(&opentelemetry::global::meter("http-spans-example"));
    let app = Router::new()
        .route("/items/{id}", get(item))
        .route("/reports", post(report))
        .route(
            "/broken",
            get(|| async { StatusCode::INTERNAL_SERVER_ERROR }),
        )
        .layer(HttpLayer::new(metrics));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:3080").await?;
    tracing::info!("listening on http://127.0.0.1:3080");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    telemetry.shutdown();
    Ok(())
}

/// Resolves at Ctrl-C, and at SIGTERM, which a container or a service
/// manager sends to stop a program.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn item(Path(id): Path<u32>) -> String {
    tracing::info!(id, "an item asked for");
    format!("item {id}\n")
}

/// Answers at once; the report is built in a trace of its own, linked to
/// this request's.
async fn report() -> (StatusCode, &'static str) {
    sokkel_telemetry::spawn_linked(
        tracing::info_span!(parent: None, "report.build", otel.name = "report.build"),
        async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            tracing::info!("report built");
        },
    );
    (StatusCode::ACCEPTED, "building\n")
}
