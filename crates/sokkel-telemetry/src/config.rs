//! What a program tells [`init`](crate::init) about itself.

use opentelemetry::{Key, KeyValue, Value};

/// What a program says about itself when it sets up telemetry: its name
/// and version, resource attributes of its own, and its filters.
///
/// Where telemetry goes is not here: the standard `OTEL_*` environment
/// variables say that, and the OpenTelemetry SDK reads them itself.
///
/// ```
/// use sokkel_telemetry::Config;
///
/// let config = Config::new("billing")
///     .with_version("1.4.0")
///     .with_attribute("deployment.environment.name", "staging")
///     .with_default_log_filter("billing=info,warn")
///     .with_export_filter("billing=debug,warn");
///
/// assert_eq!(config.service_name(), "billing");
/// assert_eq!(config.service_version(), Some("1.4.0"));
/// assert_eq!(config.attributes().len(), 1);
/// assert_eq!(config.log_filter(), "billing=info,warn");
/// assert_eq!(config.export_filter(), "billing=debug,warn");
/// ```
#[derive(Clone, Debug)]
pub struct Config {
    service_name: String,
    service_version: Option<String>,
    attributes: Vec<KeyValue>,
    log_filter: Option<String>,
    default_log_filter: String,
    export_filter: Option<String>,
    default_export_filter: String,
}

/// The filter of both the log and the export when the program gives none.
pub const DEFAULT_FILTER: &str = "info";

/// The target of the spans this crate makes itself: the HTTP layer's
/// server spans, `sokkel_telemetry::http`. Both filters let them through
/// at `info` unless they name this target themselves, such as
/// `sokkel_telemetry=off`.
pub const OWN_TARGET: &str = "sokkel_telemetry";

impl Config {
    /// A program called `service_name`: the `service.name` its telemetry
    /// carries unless `OTEL_SERVICE_NAME` or `OTEL_RESOURCE_ATTRIBUTES`
    /// names it, and the name of its tracer. Both filters are `info`.
    ///
    /// ```
    /// use sokkel_telemetry::Config;
    ///
    /// let config = Config::new("billing");
    /// assert_eq!(config.service_name(), "billing");
    /// assert_eq!(config.service_version(), None);
    /// assert_eq!(config.log_filter(), "info");
    /// ```
    pub fn new(service_name: impl Into<String>) -> Self {
        Self {
            service_name: service_name.into(),
            service_version: None,
            attributes: Vec::new(),
            log_filter: None,
            default_log_filter: DEFAULT_FILTER.to_owned(),
            export_filter: None,
            default_export_filter: DEFAULT_FILTER.to_owned(),
        }
    }

    /// The program's version, as `service.version` unless
    /// `OTEL_RESOURCE_ATTRIBUTES` gives one. Usually
    /// `env!("CARGO_PKG_VERSION")`.
    ///
    /// ```
    /// use sokkel_telemetry::Config;
    ///
    /// let config = Config::new("billing").with_version(env!("CARGO_PKG_VERSION"));
    /// assert_eq!(config.service_version(), Some(env!("CARGO_PKG_VERSION")));
    /// ```
    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.service_version = Some(version.into());
        self
    }

    /// A resource attribute every signal carries, such as
    /// `deployment.environment.name`, unless `OTEL_RESOURCE_ATTRIBUTES`
    /// sets the same key: the operator's word wins.
    ///
    /// ```
    /// use sokkel_telemetry::Config;
    ///
    /// let config = Config::new("billing")
    ///     .with_attribute("deployment.environment.name", "production")
    ///     .with_attribute("example.region", "eu-north");
    /// assert_eq!(config.attributes()[1].key.as_str(), "example.region");
    /// ```
    pub fn with_attribute(mut self, key: impl Into<Key>, value: impl Into<Value>) -> Self {
        self.attributes.push(KeyValue::new(key, value));
        self
    }

    /// What the log on standard error shows, in `tracing_subscriber`'s
    /// `EnvFilter` syntax (`RUST_LOG`'s), as the program's settings say.
    /// An empty one means the default; one that does not parse is warned
    /// of, and the default used.
    ///
    /// ```
    /// use sokkel_telemetry::Config;
    ///
    /// let config = Config::new("billing").with_log_filter("debug");
    /// assert_eq!(config.log_filter(), "debug");
    /// let config = Config::new("billing").with_log_filter("  ");
    /// assert_eq!(config.log_filter(), "info");
    /// ```
    pub fn with_log_filter(mut self, filter: impl Into<String>) -> Self {
        self.log_filter = Some(filter.into());
        self
    }

    /// The log's filter when [`with_log_filter`](Config::with_log_filter) gives
    /// none, or one that does not parse. `info` unless set.
    ///
    /// ```
    /// use sokkel_telemetry::Config;
    ///
    /// let config = Config::new("billing").with_default_log_filter("billing=debug,warn");
    /// assert_eq!(config.log_filter(), "billing=debug,warn");
    /// ```
    pub fn with_default_log_filter(mut self, filter: impl Into<String>) -> Self {
        self.default_log_filter = filter.into();
        self
    }

    /// Which spans and events go out over OTLP, in the same syntax. The
    /// exporter's own HTTP client and the SDK are never exported, whatever
    /// it says, so sending telemetry does not make more of it.
    ///
    /// ```
    /// use sokkel_telemetry::Config;
    ///
    /// let config = Config::new("billing").with_export_filter("warn,billing=info");
    /// assert_eq!(config.export_filter(), "warn,billing=info");
    /// ```
    pub fn with_export_filter(mut self, filter: impl Into<String>) -> Self {
        self.export_filter = Some(filter.into());
        self
    }

    /// The export's filter when [`with_export_filter`](Config::with_export_filter)
    /// gives none, or one that does not parse. `info` unless set.
    ///
    /// ```
    /// use sokkel_telemetry::Config;
    ///
    /// let config = Config::new("billing").with_default_export_filter("warn,billing=info");
    /// assert_eq!(config.export_filter(), "warn,billing=info");
    /// ```
    pub fn with_default_export_filter(mut self, filter: impl Into<String>) -> Self {
        self.default_export_filter = filter.into();
        self
    }

    /// The service's name.
    ///
    /// ```
    /// assert_eq!(sokkel_telemetry::Config::new("billing").service_name(), "billing");
    /// ```
    pub fn service_name(&self) -> &str {
        &self.service_name
    }

    /// The service's version, when given.
    ///
    /// ```
    /// assert_eq!(sokkel_telemetry::Config::new("billing").service_version(), None);
    /// ```
    pub fn service_version(&self) -> Option<&str> {
        self.service_version.as_deref()
    }

    /// The program's own resource attributes, in the order given.
    ///
    /// ```
    /// let config = sokkel_telemetry::Config::new("billing").with_attribute("example.region", "eu");
    /// assert_eq!(config.attributes()[0].value.as_str(), "eu");
    /// ```
    pub fn attributes(&self) -> &[KeyValue] {
        &self.attributes
    }

    /// The log's filter: the one given, or the default when none or an
    /// empty one is.
    ///
    /// ```
    /// let config = sokkel_telemetry::Config::new("billing");
    /// assert_eq!(config.log_filter(), "info");
    /// ```
    pub fn log_filter(&self) -> &str {
        pick(self.log_filter.as_deref(), &self.default_log_filter)
    }

    /// The export's filter: the one given, or the default when none or an
    /// empty one is.
    ///
    /// ```
    /// let config = sokkel_telemetry::Config::new("billing");
    /// assert_eq!(config.export_filter(), "info");
    /// ```
    pub fn export_filter(&self) -> &str {
        pick(self.export_filter.as_deref(), &self.default_export_filter)
    }

    /// The directives the log on standard error is filtered with: the
    /// log's filter, and this crate's own spans at `info` unless the filter
    /// names [`OWN_TARGET`].
    ///
    /// ```
    /// use sokkel_telemetry::Config;
    ///
    /// let config = Config::new("billing").with_log_filter("billing=debug,warn");
    /// assert_eq!(config.log_directives(), "billing=debug,warn,sokkel_telemetry=info");
    /// let config = Config::new("billing").with_log_filter("warn,sokkel_telemetry=off");
    /// assert_eq!(config.log_directives(), "warn,sokkel_telemetry=off");
    /// ```
    pub fn log_directives(&self) -> String {
        directives(self.log_filter())
    }

    /// The directives what goes out over OTLP is filtered with: the
    /// export's filter, this crate's own spans at `info` unless the filter
    /// names [`OWN_TARGET`], and [`NEVER_EXPORTED`](crate::NEVER_EXPORTED).
    ///
    /// ```
    /// use sokkel_telemetry::{Config, NEVER_EXPORTED};
    ///
    /// let config = Config::new("billing").with_export_filter("warn,billing=info");
    /// assert_eq!(
    ///     config.export_directives(),
    ///     format!("warn,billing=info,sokkel_telemetry=info,{NEVER_EXPORTED}")
    /// );
    /// ```
    pub fn export_directives(&self) -> String {
        format!(
            "{},{}",
            directives(self.export_filter()),
            crate::NEVER_EXPORTED
        )
    }

    pub(crate) fn default_log(&self) -> &str {
        &self.default_log_filter
    }

    pub(crate) fn default_export(&self) -> &str {
        &self.default_export_filter
    }
}

/// `filter`, with this crate's own spans at `info` unless it names them.
pub(crate) fn directives(filter: &str) -> String {
    if filter.contains(OWN_TARGET) {
        filter.to_owned()
    } else {
        format!("{filter},{OWN_TARGET}=info")
    }
}

fn pick<'a>(given: Option<&'a str>, default: &'a str) -> &'a str {
    match given.map(str::trim) {
        Some(filter) if !filter.is_empty() => filter,
        _ => default,
    }
}
