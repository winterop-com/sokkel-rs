//! A short job that logs, traces and counts: run it as it is and it prints
//! its log on standard error; give it an OTLP endpoint and it also sends
//! its traces, metrics and logs there.
//!
//! ```sh
//! cargo run -p sokkel-telemetry --example export
//!
//! # With a local collector or Grafana's otel-lgtm image on port 4318:
//! OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 \
//!     cargo run -p sokkel-telemetry --example export
//! ```

use std::time::Duration;

use opentelemetry::KeyValue;
use sokkel_telemetry::Config;

fn main() {
    let telemetry = sokkel_telemetry::init(
        Config::new("export-example")
            .with_version(env!("CARGO_PKG_VERSION"))
            .with_attribute("deployment.environment.name", "example")
            .with_default_log_filter("export=info,warn")
            .with_default_export_filter("export=info,warn"),
    );
    if telemetry.exporting() {
        tracing::info!("exporting: {:?}", telemetry.signals());
    } else {
        tracing::info!(
            "printing only: set OTEL_EXPORTER_OTLP_ENDPOINT, such as http://127.0.0.1:4318, to export"
        );
    }

    let meter = opentelemetry::global::meter("export-example");
    let processed = meter
        .u64_counter("example.items.processed")
        .with_unit("{item}")
        .with_description("Items the job processed.")
        .build();

    let job = tracing::info_span!("job.run", otel.name = "job.run", job.items = 3);
    job.in_scope(|| {
        for item in 1..=3 {
            let step = tracing::info_span!("job.item", job.item = item);
            let _entered = step.enter();
            std::thread::sleep(Duration::from_millis(20));
            processed.add(1, &[KeyValue::new("job.kind", "example")]);
            tracing::info!(item, "processed");
        }
    });
    tracing::warn!("a warning, exported as a log record carrying no trace");

    // Send what is queued before the process ends.
    telemetry.shutdown();
}
