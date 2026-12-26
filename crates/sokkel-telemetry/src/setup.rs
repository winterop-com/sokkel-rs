//! Setting up the log, the tracer, the meter and the logger, once.

use opentelemetry::trace::TracerProvider as _;
use opentelemetry::{Key, KeyValue, global};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::logs::SdkLoggerProvider;
use opentelemetry_sdk::metrics::SdkMeterProvider;
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing_subscriber::field::RecordFields;
use tracing_subscriber::fmt::FormatFields;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

use crate::{Config, Signals};

/// What is never exported, whatever the export filter says: the exporter's
/// own HTTP client and the SDK. If they were exported, their logs about
/// the export would become more telemetry to send.
pub const NEVER_EXPORTED: &str = "opentelemetry=off,hyper=off,h2=off,reqwest=off";

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The resource that every signal has. It is what the SDK finds in
/// `OTEL_SERVICE_NAME` and `OTEL_RESOURCE_ATTRIBUTES`. For what they leave
/// out, it is the config's service name, version and attributes. The
/// operator's variables replace the program's values.
///
/// ```
/// use opentelemetry::Key;
/// use sokkel_telemetry::{Config, resource};
///
/// let config = Config::new("billing")
///     .with_version("1.4.0")
///     .with_attribute("deployment.environment.name", "staging");
/// let resource = resource(&config);
/// let get = |key: &'static str| resource.get(&Key::from_static_str(key)).map(|v| v.to_string());
///
/// # if std::env::var_os("OTEL_SERVICE_NAME").is_none() && std::env::var_os("OTEL_RESOURCE_ATTRIBUTES").is_none() {
/// assert_eq!(get("service.name").as_deref(), Some("billing"));
/// assert_eq!(get("service.version").as_deref(), Some("1.4.0"));
/// assert_eq!(get("deployment.environment.name").as_deref(), Some("staging"));
/// # }
/// ```
pub fn resource(config: &Config) -> Resource {
    let found = Resource::builder().build();
    let has = |key: &str| found.get(&Key::new(key.to_owned())).is_some();
    let named = found
        .get(&Key::from_static_str("service.name"))
        .is_some_and(|name| !name.as_str().starts_with("unknown_service"));
    let mut ours = Vec::new();
    if let Some(version) = config.service_version()
        && !has("service.version")
    {
        ours.push(KeyValue::new("service.version", version.to_owned()));
    }
    for attribute in config.attributes() {
        if !has(attribute.key.as_str()) {
            ours.push(attribute.clone());
        }
    }
    let mut builder = Resource::builder().with_attributes(ours);
    if !named {
        builder = builder.with_service_name(config.service_name().to_owned());
    }
    builder.build()
}

/// The providers that export telemetry while the program runs. When it is
/// dropped (or when you call [`Telemetry::shutdown`]), it sends what is
/// still queued and stops their threads. Keep it in `main` until the
/// program ends, so that the last telemetry is not lost.
///
/// ```
/// use sokkel_telemetry::Telemetry;
///
/// // What `init` gives back when no endpoint is set: nothing to stop.
/// let telemetry = Telemetry::default();
/// assert!(!telemetry.exporting());
/// telemetry.shutdown();
/// ```
#[derive(Default)]
#[must_use = "dropping it stops exporting"]
pub struct Telemetry {
    tracer: Option<SdkTracerProvider>,
    meter: Option<SdkMeterProvider>,
    logger: Option<SdkLoggerProvider>,
}

impl std::fmt::Debug for Telemetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Telemetry")
            .field("traces", &self.tracer.is_some())
            .field("metrics", &self.meter.is_some())
            .field("logs", &self.logger.is_some())
            .finish()
    }
}

impl Telemetry {
    /// Whether anything is exported.
    ///
    /// ```
    /// assert!(!sokkel_telemetry::Telemetry::default().exporting());
    /// ```
    pub fn exporting(&self) -> bool {
        self.signals().any()
    }

    /// Which signals are exported.
    ///
    /// ```
    /// use sokkel_telemetry::{Signals, Telemetry};
    ///
    /// assert_eq!(Telemetry::default().signals(), Signals::default());
    /// ```
    pub fn signals(&self) -> Signals {
        Signals {
            traces: self.tracer.is_some(),
            metrics: self.meter.is_some(),
            logs: self.logger.is_some(),
        }
    }

    /// Send what is queued, and stop the export. Problems are printed to
    /// standard error, because the log is possibly not available at that
    /// time.
    ///
    /// ```
    /// sokkel_telemetry::Telemetry::default().shutdown();
    /// ```
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        if let Some(tracer) = self.tracer.take()
            && let Err(e) = tracer.shutdown()
        {
            eprintln!("telemetry: stopping the traces: {e}");
        }
        if let Some(meter) = self.meter.take()
            && let Err(e) = meter.shutdown()
        {
            eprintln!("telemetry: stopping the metrics: {e}");
        }
        if let Some(logger) = self.logger.take()
            && let Err(e) = logger.shutdown()
        {
            eprintln!("telemetry: stopping the logs: {e}");
        }
    }
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Set up the log on standard error, always, and the OTLP exporters that
/// the environment asks for (see [`Signals::from_env`]). Call it once, as
/// the first thing in `main`. Keep what it returns until the program ends.
///
/// With an endpoint set, it installs these:
///
/// - the global tracer provider. Spans from `tracing` become OpenTelemetry
///   spans, and their `otel.*` fields give their name and shape.
/// - the global meter provider (for `opentelemetry::global::meter`)
/// - the W3C trace-context propagator
/// - a bridge that sends `tracing` events as OpenTelemetry logs
///
/// Without an endpoint, nothing is built: there is no exporter and no
/// thread, and nothing is sent.
///
/// A problem is logged as a warning, and the rest continues. Examples are
/// an exporter that cannot be built, a filter that does not parse, or a
/// subscriber that is already set. Telemetry never prevents the start of a
/// program.
///
/// ```no_run
/// use sokkel_telemetry::Config;
///
/// fn main() {
///     let telemetry = sokkel_telemetry::init(
///         Config::new("billing").with_version(env!("CARGO_PKG_VERSION")),
///     );
///     tracing::info!("started");
///     // ... run ...
///     telemetry.shutdown();
/// }
/// ```
pub fn init(config: Config) -> Telemetry {
    let signals = Signals::from_env(env);
    let mut problems = Vec::new();
    let resource = signals.any().then(|| resource(&config));
    let tracer = resource.as_ref().filter(|_| signals.traces).and_then(|r| {
        opentelemetry_otlp::SpanExporter::builder()
            .with_http()
            .build()
            .map(|exporter| {
                SdkTracerProvider::builder()
                    .with_resource(r.clone())
                    .with_batch_exporter(exporter)
                    .build()
            })
            .map_err(|e| problems.push(format!("traces: {e}")))
            .ok()
    });
    let meter = resource.as_ref().filter(|_| signals.metrics).and_then(|r| {
        opentelemetry_otlp::MetricExporter::builder()
            .with_http()
            .build()
            .map(|exporter| {
                SdkMeterProvider::builder()
                    .with_resource(r.clone())
                    .with_periodic_exporter(exporter)
                    .build()
            })
            .map_err(|e| problems.push(format!("metrics: {e}")))
            .ok()
    });
    let logger = resource.as_ref().filter(|_| signals.logs).and_then(|r| {
        opentelemetry_otlp::LogExporter::builder()
            .with_http()
            .build()
            .map(|exporter| {
                SdkLoggerProvider::builder()
                    .with_resource(r.clone())
                    .with_batch_exporter(exporter)
                    .build()
            })
            .map_err(|e| problems.push(format!("logs: {e}")))
            .ok()
    });

    let mut warnings = Vec::new();
    let log_filter = config.log_filter();
    let shown = EnvFilter::try_new(config.log_directives()).unwrap_or_else(|e| {
        warnings.push(format!("the log filter {log_filter:?} does not parse: {e}"));
        EnvFilter::new(crate::config::directives(config.default_log()))
    });
    let mut exported = || {
        let wanted = config.export_filter();
        EnvFilter::try_new(config.export_directives()).unwrap_or_else(|e| {
            warnings.push(format!("the export filter {wanted:?} does not parse: {e}"));
            EnvFilter::new(format!(
                "{},{NEVER_EXPORTED}",
                crate::config::directives(config.default_export())
            ))
        })
    };
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .fmt_fields(Fields)
        .with_filter(shown);
    let spans = tracer.as_ref().map(|provider| {
        global::set_text_map_propagator(TraceContextPropagator::new());
        global::set_tracer_provider(provider.clone());
        tracing_opentelemetry::layer()
            .with_tracer(provider.tracer(config.service_name().to_owned()))
            .with_filter(exported())
    });
    if let Some(provider) = &meter {
        global::set_meter_provider(provider.clone());
    }
    let logs = logger
        .as_ref()
        .map(|provider| OpenTelemetryTracingBridge::new(provider).with_filter(exported()));
    if let Err(e) = tracing_subscriber::registry()
        .with(stderr)
        .with(spans)
        .with(logs)
        .try_init()
    {
        eprintln!("telemetry: a tracing subscriber is set already, so this one is not: {e}");
    }

    for problem in problems {
        tracing::warn!("telemetry is not exported: {problem}");
    }
    for warning in warnings {
        tracing::warn!("telemetry: {warning}");
    }
    warn_of_protocol();
    let telemetry = Telemetry {
        tracer,
        meter,
        logger,
    };
    let signals = telemetry.signals();
    if signals.any() {
        let sent: Vec<&str> = [
            (signals.traces, "traces"),
            (signals.metrics, "metrics"),
            (signals.logs, "logs"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect();
        tracing::info!(
            "exporting {} over OTLP to {}",
            sent.join(", "),
            env("OTEL_EXPORTER_OTLP_ENDPOINT")
                .and_then(|url| where_to(&url))
                .unwrap_or_else(|| "the endpoints set".to_owned())
        );
    }
    telemetry
}

/// How the log on standard error writes fields: as `name=value`, and the
/// message bare, as the default does, but without the `otel.*` fields that
/// only tell the OpenTelemetry layer what to name a span and how it went.
struct Fields;

impl<'w> FormatFields<'w> for Fields {
    fn format_fields<R: RecordFields>(&self, writer: Writer<'w>, fields: R) -> std::fmt::Result {
        let mut visit = Visit {
            writer,
            first: true,
            result: Ok(()),
        };
        fields.record(&mut visit);
        visit.result
    }
}

struct Visit<'w> {
    writer: Writer<'w>,
    first: bool,
    result: std::fmt::Result,
}

impl tracing::field::Visit for Visit<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let name = field.name();
        if self.result.is_err() || name.starts_with("otel.") {
            return;
        }
        let space = if self.first { "" } else { " " };
        self.first = false;
        self.result = if name == "message" {
            write!(self.writer, "{space}{value:?}")
        } else {
            write!(self.writer, "{space}{name}={value:?}")
        };
    }
}

/// An endpoint's scheme, host and port, for the log: never its path,
/// query or credentials, which may hold a key.
fn where_to(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    (!scheme.is_empty() && !host.is_empty()).then(|| format!("{scheme}://{host}"))
}

/// Only OTLP over HTTP with protobuf is built in; say so when the
/// environment asks for another protocol.
fn warn_of_protocol() {
    for name in [
        "OTEL_EXPORTER_OTLP_PROTOCOL",
        "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL",
        "OTEL_EXPORTER_OTLP_METRICS_PROTOCOL",
        "OTEL_EXPORTER_OTLP_LOGS_PROTOCOL",
    ] {
        if let Some(protocol) = env(name).filter(|p| !p.trim().is_empty())
            && protocol.trim() != "http/protobuf"
        {
            tracing::warn!(
                "{name} is {protocol}, but telemetry is sent over http/protobuf only: point the endpoint at an OTLP/HTTP receiver (port 4318 by default)"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn the_log_shows_where_telemetry_goes_but_never_a_key() {
        assert_eq!(
            where_to("https://client:key@otlp.example.com:4318/v1/traces?key=x").as_deref(),
            Some("https://otlp.example.com:4318")
        );
        assert_eq!(
            where_to(" http://127.0.0.1:4318 ").as_deref(),
            Some("http://127.0.0.1:4318")
        );
        assert_eq!(where_to("not a url"), None);
    }

    #[test]
    fn the_resource_names_the_service_its_version_and_attributes() {
        let config = Config::new("example-service")
            .with_version("1.2.3")
            .with_attribute("deployment.environment.name", "staging")
            .with_attribute("example.cell", "north");
        let r = resource(&config);
        let get = |k: &'static str| r.get(&Key::from_static_str(k)).map(|v| v.to_string());
        // OTEL_SERVICE_NAME, when the tests run with it, names it instead.
        if std::env::var("OTEL_SERVICE_NAME").is_err() {
            assert_eq!(get("service.name").as_deref(), Some("example-service"));
        }
        assert_eq!(get("service.version").as_deref(), Some("1.2.3"));
        assert_eq!(
            get("deployment.environment.name").as_deref(),
            Some("staging")
        );
        assert_eq!(get("example.cell").as_deref(), Some("north"));
        let bare = resource(&Config::new("example-service"));
        assert!(
            bare.get(&Key::from_static_str("deployment.environment.name"))
                .is_none()
        );
        assert!(bare.get(&Key::from_static_str("service.version")).is_none());
    }
}
