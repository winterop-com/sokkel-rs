//! What a program tells [`init`](crate::init) about itself.

use opentelemetry::{Key, KeyValue, Value};

/// What a program says about itself when it sets up telemetry: its name
/// and version, resource attributes of its own, and its filters.
///
/// It does not say where telemetry goes. The standard `OTEL_*` environment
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

/// The target of the spans that this crate makes itself, such as the
/// server spans of the HTTP layer (`sokkel_telemetry::http`). Both filters
/// let them through at `info`, unless they name this target themselves,
/// such as `sokkel_telemetry=off`.
pub const OWN_TARGET: &str = "sokkel_telemetry";

impl Config {
    /// A program with the name `service_name`. It is the name of the
    /// program's tracer. It is also the `service.name` of its telemetry,
    /// unless `OTEL_SERVICE_NAME` or `OTEL_RESOURCE_ATTRIBUTES` gives one.
    /// Both filters are `info`.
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

    /// The program's version. It is sent as `service.version`, unless
    /// `OTEL_RESOURCE_ATTRIBUTES` gives one. It is usually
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

    /// A resource attribute that every signal has, such as
    /// `deployment.environment.name`. If `OTEL_RESOURCE_ATTRIBUTES` sets
    /// the same key, the value of the operator is used.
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

    /// What the log on standard error shows, as the program's settings
    /// say. The syntax is that of `tracing_subscriber`'s `EnvFilter`
    /// (`RUST_LOG`'s). An empty filter means the default. If a filter does
    /// not parse, a warning is logged and the default is used.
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

    /// The log's filter when [`with_log_filter`](Config::with_log_filter)
    /// gives none, or one that does not parse. It is `info` unless set.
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

    /// Which spans and events are sent over OTLP, in the same syntax. The
    /// exporter's own HTTP client and the SDK are never exported, whatever
    /// the filter says. Thus the export of telemetry does not make more
    /// telemetry.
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

    /// The export's filter when
    /// [`with_export_filter`](Config::with_export_filter) gives none, or
    /// one that does not parse. It is `info` unless set.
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

    /// The service's version, if given.
    ///
    /// ```
    /// assert_eq!(sokkel_telemetry::Config::new("billing").service_version(), None);
    /// ```
    pub fn service_version(&self) -> Option<&str> {
        self.service_version.as_deref()
    }

    /// The program's own resource attributes, in the order that they were
    /// given.
    ///
    /// ```
    /// let config = sokkel_telemetry::Config::new("billing").with_attribute("example.region", "eu");
    /// assert_eq!(config.attributes()[0].value.as_str(), "eu");
    /// ```
    pub fn attributes(&self) -> &[KeyValue] {
        &self.attributes
    }

    /// The log's filter: the one given, or the default when there is none
    /// or it is empty.
    ///
    /// ```
    /// let config = sokkel_telemetry::Config::new("billing");
    /// assert_eq!(config.log_filter(), "info");
    /// ```
    pub fn log_filter(&self) -> &str {
        pick(self.log_filter.as_deref(), &self.default_log_filter)
    }

    /// The export's filter: the one given, or the default when there is
    /// none or it is empty.
    ///
    /// ```
    /// let config = sokkel_telemetry::Config::new("billing");
    /// assert_eq!(config.export_filter(), "info");
    /// ```
    pub fn export_filter(&self) -> &str {
        pick(self.export_filter.as_deref(), &self.default_export_filter)
    }

    /// The directives that filter the log on standard error. They are the
    /// log's filter, and this crate's own spans at `info` unless the
    /// filter names [`OWN_TARGET`].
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

    /// The directives that filter what is sent over OTLP. They are:
    ///
    /// - the export's filter
    /// - this crate's own spans at `info`, unless the filter names
    ///   [`OWN_TARGET`]
    /// - [`NEVER_EXPORTED`](crate::NEVER_EXPORTED)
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
