//! Telemetry: the log on stderr, always, and OpenTelemetry's traces,
//! metrics and logs sent over OTLP (HTTP with protobuf) when an endpoint is
//! set, set up by `sokkel-telemetry` with what is this server's: its name
//! and version, the deployment environment, and the filters.
//!
//! Exporting is configured by the standard OpenTelemetry environment
//! variables, which the SDK reads itself (`OTEL_EXPORTER_OTLP_ENDPOINT`,
//! `OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_SERVICE_NAME`,
//! `OTEL_RESOURCE_ATTRIBUTES` and the rest); without an endpoint nothing
//! is built. `make observe` starts a local stack to send to.
//!
//! The HTTP side is `sokkel_telemetry::http::HttpLayer`, on the router in
//! [`crate::app`]: a span per request named by its route, `traceparent`
//! continued, 5xx marked as errors, and the `http.server.*` metrics.

use sokkel_telemetry::Config;

pub use sokkel_telemetry::Telemetry;

/// What the log on stderr shows when `telemetry.log_filter` (or
/// `RUST_LOG`) does not say.
pub const LOG_FILTER: &str = "app_name=info,app_name_server=info,opentelemetry=warn";

/// Which spans and events go out over OTLP when `telemetry.export_filter`
/// does not say, in `RUST_LOG`'s syntax.
pub const EXPORT_FILTER: &str = "warn,app_name=info,app_name_server=info";

/// The service's name when neither `OTEL_SERVICE_NAME` nor
/// `OTEL_RESOURCE_ATTRIBUTES` names it, and the name its meters go by.
pub const SERVICE_NAME: &str = "app-name-server";

/// What this server tells `sokkel-telemetry`: its name and version, the
/// deployment environment (`telemetry.environment`, as
/// `deployment.environment.name`) when it is set, and its filters.
pub fn config(settings: &crate::config::Telemetry) -> Config {
    let mut config = Config::new(SERVICE_NAME)
        .with_version(env!("CARGO_PKG_VERSION"))
        .with_default_log_filter(LOG_FILTER)
        .with_log_filter(settings.log_filter.clone())
        .with_default_export_filter(EXPORT_FILTER)
        .with_export_filter(settings.export_filter.clone());
    let environment = settings
        .environment
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    if let Some(environment) = environment {
        config = config.with_attribute("deployment.environment.name", environment.to_owned());
    }
    config
}

/// Set up the log on stderr and the OTLP exporters the environment asks
/// for. Call once, first thing, and keep what it returns until the
/// program ends.
pub fn init(settings: &crate::config::Telemetry) -> Telemetry {
    sokkel_telemetry::init(config(settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_filters_mean_the_defaults() {
        let settings = crate::config::Telemetry {
            environment: Some(" ".into()),
            log_filter: String::new(),
            export_filter: " ".into(),
        };
        let config = config(&settings);
        assert_eq!(config.log_filter(), LOG_FILTER);
        assert_eq!(config.export_filter(), EXPORT_FILTER);
        assert_eq!(config.service_name(), SERVICE_NAME);
    }
}
