//! Which signals the environment asks to export.

/// Which signals are sent over OTLP, as the standard environment variables
/// say.
///
/// ```
/// use sokkel_telemetry::Signals;
///
/// let env = |name: &str| (name == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| "http://127.0.0.1:4318".to_owned());
/// let signals = Signals::from_env(env);
/// assert!(signals.traces && signals.metrics && signals.logs);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signals {
    /// Whether traces are exported.
    pub traces: bool,
    /// Whether metrics are exported.
    pub metrics: bool,
    /// Whether logs are exported.
    pub logs: bool,
}

impl Signals {
    /// The signals that the environment `env` asks for. A signal is
    /// exported when both of these are true:
    ///
    /// - It has an endpoint: the general one
    ///   (`OTEL_EXPORTER_OTLP_ENDPOINT`), or its own (such as
    ///   `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`).
    /// - It is not turned off with `none` in its exporter variable (such
    ///   as `OTEL_TRACES_EXPORTER`).
    ///
    /// `OTEL_SDK_DISABLED=true` turns them all off.
    ///
    /// `env` looks up a variable. Use `|name| std::env::var(name).ok()`
    /// for the variables of the process, or a map for a test.
    ///
    /// ```
    /// use std::collections::HashMap;
    /// use sokkel_telemetry::Signals;
    ///
    /// let vars = HashMap::from([
    ///     ("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT", "http://127.0.0.1:4318/v1/metrics"),
    /// ]);
    /// let signals = Signals::from_env(|name| vars.get(name).map(|v| v.to_string()));
    /// assert_eq!(signals, Signals { traces: false, metrics: true, logs: false });
    ///
    /// // Nothing is exported without an endpoint.
    /// assert!(!Signals::from_env(|_| None).any());
    /// ```
    pub fn from_env(env: impl Fn(&str) -> Option<String>) -> Signals {
        let set = |name: &str| env(name).is_some_and(|v| !v.trim().is_empty());
        if env("OTEL_SDK_DISABLED").is_some_and(|v| v.trim().eq_ignore_ascii_case("true")) {
            return Signals::default();
        }
        let general = set("OTEL_EXPORTER_OTLP_ENDPOINT");
        let wanted = |signal: &str, exporter: &str| {
            (general || set(&format!("OTEL_EXPORTER_OTLP_{signal}_ENDPOINT")))
                && !env(exporter).is_some_and(|v| v.trim().eq_ignore_ascii_case("none"))
        };
        Signals {
            traces: wanted("TRACES", "OTEL_TRACES_EXPORTER"),
            metrics: wanted("METRICS", "OTEL_METRICS_EXPORTER"),
            logs: wanted("LOGS", "OTEL_LOGS_EXPORTER"),
        }
    }

    /// Whether any signal is exported.
    ///
    /// ```
    /// use sokkel_telemetry::Signals;
    ///
    /// assert!(!Signals::default().any());
    /// assert!(Signals { logs: true, ..Signals::default() }.any());
    /// ```
    pub fn any(self) -> bool {
        self.traces || self.metrics || self.logs
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn vars<'a>(set: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            set.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn nothing_is_exported_without_an_endpoint() {
        assert!(!Signals::from_env(vars(&[])).any());
        assert!(!Signals::from_env(vars(&[("OTEL_EXPORTER_OTLP_ENDPOINT", " ")])).any());
        assert!(
            !Signals::from_env(vars(&[
                ("OTEL_SERVICE_NAME", "example"),
                ("OTEL_TRACES_SAMPLER", "always_on")
            ]))
            .any()
        );
    }

    #[test]
    fn an_endpoint_turns_signals_on_and_the_standard_switches_turn_them_off() {
        let all = Signals {
            traces: true,
            metrics: true,
            logs: true,
        };
        let endpoint = ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:4318");
        assert_eq!(Signals::from_env(vars(&[endpoint])), all);
        assert_eq!(
            Signals::from_env(vars(&[endpoint, ("OTEL_SDK_DISABLED", "TRUE")])),
            Signals::default()
        );
        assert_eq!(
            Signals::from_env(vars(&[endpoint, ("OTEL_SDK_DISABLED", "false")])),
            all
        );
        assert_eq!(
            Signals::from_env(vars(&[endpoint, ("OTEL_LOGS_EXPORTER", "none")])),
            Signals { logs: false, ..all }
        );
        assert_eq!(
            Signals::from_env(vars(&[(
                "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
                "http://127.0.0.1:4318/v1/metrics"
            )])),
            Signals {
                metrics: true,
                ..Signals::default()
            }
        );
    }
}
