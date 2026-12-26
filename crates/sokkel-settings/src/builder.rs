//! Reading the sources, merging them in order, and loading the settings.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::Settings;
use crate::de::{DeError, from_tree};
use crate::dotenv;
use crate::error::{Error, Problem};
use crate::explain::Explanation;
use crate::format::Format;
use crate::schema::{Leaf, Schema};
use crate::validate::Violations;
use crate::value::{Origin, Value, ValueKind};

/// A source of settings that you write yourself: a vault, a database, a
/// remote store, a command line. It returns a map of keys to values. Each
/// value carries the [`Origin`] that listings and errors show.
///
/// Values can be typed ([`Value::from_serialize`]) or text
/// ([`Value::string`]). Text converts to the type of the field, as
/// environment variables do.
///
/// ```
/// use sokkel_settings::{Origin, Provider, Settings, Value};
/// use serde::Deserialize;
///
/// /// Settings kept in some store the program can query.
/// struct Store;
///
/// impl Provider for Store {
///     fn name(&self) -> String {
///         "the settings store".into()
///     }
///
///     fn provide(&self) -> Result<Value, String> {
///         let origin = Origin::Custom { name: self.name() };
///         let mut root = Value::map(origin.clone());
///         root.insert("port", Value::string("9000", origin.clone()));
///         root.insert("database.pool", Value::string("12", origin));
///         Ok(root)
///     }
/// }
///
/// #[derive(Deserialize, Settings)]
/// struct Config {
///     #[setting(default = 8080)]
///     port: u16,
///     #[setting(nested)]
///     database: Database,
/// }
///
/// #[derive(Deserialize, Settings)]
/// struct Database {
///     #[setting(default = 5)]
///     pool: u32,
/// }
///
/// let config = Config::builder().no_env().provider(Store).load()?;
/// assert_eq!(config.port, 9000);
/// assert_eq!(config.database.pool, 12);
///
/// // Where each value came from:
/// let listing = Config::builder().no_env().provider(Store).explain()?;
/// let port = listing.get("port").unwrap();
/// assert_eq!(port.origin.as_ref().unwrap().to_string(), "the settings store");
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// A provider that fails stops the load. The error has its name and
/// message:
///
/// ```
/// use sokkel_settings::{Provider, Settings, Value};
///
/// struct Offline;
///
/// impl Provider for Offline {
///     fn name(&self) -> String {
///         "vault".into()
///     }
///     fn provide(&self) -> Result<Value, String> {
///         Err("connection refused".into())
///     }
/// }
///
/// # #[derive(Debug, serde::Deserialize, Settings)]
/// # struct Config { #[setting(default = 8080)] port: u16 }
/// let error = Config::builder().no_env().provider(Offline).load().unwrap_err();
/// assert_eq!(error.to_string(), "cannot load settings: vault: connection refused");
/// ```
pub trait Provider: Send + Sync {
    /// The name shown when it fails, such as `vault`.
    ///
    /// ```
    /// # use sokkel_settings::{Provider, Value};
    /// struct Vault;
    /// impl Provider for Vault {
    ///     fn name(&self) -> String {
    ///         "vault".into()
    ///     }
    ///     # fn provide(&self) -> Result<Value, String> { Err(String::new()) }
    /// }
    /// assert_eq!(Vault.name(), "vault");
    /// ```
    fn name(&self) -> String;

    /// The settings that it supplies, as a map. Give its values an
    /// [`Origin::Custom`], so that listings can say where they came from.
    /// An `Err` is reported as a problem with this provider.
    ///
    /// ```
    /// # use sokkel_settings::{Origin, Provider, Value};
    /// struct Fixed;
    /// impl Provider for Fixed {
    ///     # fn name(&self) -> String { "fixed".into() }
    ///     fn provide(&self) -> Result<Value, String> {
    ///         let origin = Origin::Custom { name: "fixed".into() };
    ///         let mut root = Value::map(origin.clone());
    ///         root.insert("port", Value::string("9000", origin));
    ///         Ok(root)
    ///     }
    /// }
    /// let tree = Fixed.provide().unwrap();
    /// assert_eq!(tree.get("port").unwrap().as_str(), Some("9000"));
    /// ```
    fn provide(&self) -> Result<Value, String>;
}

/// A value tree is a provider of itself, named after its origin. This is
/// the quickest way to add a fixed layer, especially in tests.
///
/// ```
/// use sokkel_settings::{Origin, Settings, Value};
///
/// # #[derive(Debug, serde::Deserialize, Settings)]
/// # struct Config { #[setting(default = 8080)] port: u16 }
/// let origin = Origin::Custom { name: "test overrides".into() };
/// let mut layer = Value::map(origin.clone());
/// layer.insert("port", Value::string("1234", origin));
///
/// let config = Config::builder().no_env().provider(layer).load()?;
/// assert_eq!(config.port, 1234);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
impl Provider for Value {
    fn name(&self) -> String {
        self.origin().to_string()
    }

    fn provide(&self) -> Result<Value, String> {
        Ok(self.clone())
    }
}

/// One layer of settings. A [`Builder`] merges its sources in order, each
/// over the ones before it. [`Builder::sources`] changes the order or
/// leaves some out.
///
/// ```
/// use sokkel_settings::{Settings, Source};
///
/// # #[derive(Debug, serde::Deserialize, Settings)]
/// # #[settings(env_prefix = "APP_")]
/// # struct Config { #[setting(default = 8080)] port: u16 }
/// // Only defaults and the environment: no files of any kind.
/// let config = Config::builder()
///     .sources([Source::Defaults, Source::Env])
///     .env_vars([("APP_PORT", "9000")])
///     .dotenv_contents("APP_PORT=1\n") // not read: DotEnv is not a source
///     .load()?;
/// assert_eq!(config.port, 9000);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
#[derive(Clone)]
#[non_exhaustive]
pub enum Source {
    /// The defaults declared on the fields.
    Defaults,
    /// The `.env` file, set with [`Builder::dotenv`] or `#[settings(dotenv)]`.
    DotEnv,
    /// The config file, set with [`Builder::file`] or named by the variable
    /// set with [`Builder::config_env`].
    File,
    /// The secrets directory, set with [`Builder::secrets_dir`].
    SecretsDir,
    /// The environment variables: the process environment, or the
    /// variables given with [`Builder::env_vars`].
    Env,
    /// A custom provider. See [`Source::provider`].
    Provider(Arc<dyn Provider>),
}

impl Source {
    /// A custom provider as a source. You can put it at any position in
    /// the order.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Settings, Source, Value};
    ///
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let origin = Origin::Custom { name: "site defaults".into() };
    /// let mut site = Value::map(origin.clone());
    /// site.insert("port", Value::string("8000", origin));
    ///
    /// // Above the built-in defaults, below everything else.
    /// let mut order = Source::default_order();
    /// order.insert(1, Source::provider(site));
    ///
    /// let config = Config::builder().sources(order.clone()).no_env().load()?;
    /// assert_eq!(config.port, 8000);
    /// let config = Config::builder().sources(order).env_vars([("APP_PORT", "9000")]).load()?;
    /// assert_eq!(config.port, 9000);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn provider(provider: impl Provider + 'static) -> Self {
        Self::Provider(Arc::new(provider))
    }

    /// The order that a builder starts with, lowest first: defaults,
    /// `.env`, the config file, the secrets directory, then the
    /// environment.
    ///
    /// ```
    /// use sokkel_settings::Source;
    ///
    /// let order = format!("{:?}", Source::default_order());
    /// assert_eq!(order, "[Defaults, DotEnv, File, SecretsDir, Env]");
    /// ```
    pub fn default_order() -> Vec<Source> {
        vec![
            Source::Defaults,
            Source::DotEnv,
            Source::File,
            Source::SecretsDir,
            Source::Env,
        ]
    }
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Defaults => f.write_str("Defaults"),
            Source::DotEnv => f.write_str("DotEnv"),
            Source::File => f.write_str("File"),
            Source::SecretsDir => f.write_str("SecretsDir"),
            Source::Env => f.write_str("Env"),
            Source::Provider(p) => f.debug_tuple("Provider").field(&p.name()).finish(),
        }
    }
}

#[derive(Clone)]
enum DotEnvInput {
    Path(PathBuf),
    Contents(String),
}

/// Loads a [`Settings`] struct from its sources.
///
/// [`Settings::builder`] makes one. It starts from what the struct
/// declares (`env_prefix`, `nested_delimiter`, `config_file`,
/// `config_env`, `dotenv`). It reads the process environment, and merges
/// [`Source::default_order`].
///
/// Each method changes one of those and returns the builder, so you can
/// chain the calls. [`load`](Self::load) is the last call. A builder can
/// load more than once.
///
/// Its `Debug` output shows the setup. It never shows the values of
/// variables or the `.env` contents given to it.
///
/// ```
/// use sokkel_settings::Settings;
/// use serde::Deserialize;
///
/// #[derive(Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     #[setting(default = 8080)]
///     port: u16,
/// }
///
/// let config = Config::builder()
///     .env_vars([("APP_PORT", "9090")]) // instead of the process environment
///     .dotenv_contents("APP_PORT=7070\n") // only a fallback
///     .load()
///     .unwrap();
/// assert_eq!(config.port, 9090);
/// ```
pub struct Builder<T> {
    schema: &'static Schema,
    env_prefix: String,
    nested_delimiter: String,
    env: Option<BTreeMap<String, String>>,
    dotenv: Option<DotEnvInput>,
    file: Option<(PathBuf, bool)>,
    config_env: Option<String>,
    secrets_dir: Option<PathBuf>,
    sources: Vec<Source>,
    marker: PhantomData<fn() -> T>,
}

impl<T> fmt::Debug for Builder<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builder")
            .field("settings", &self.schema.name())
            .field("env_prefix", &self.env_prefix)
            .field("nested_delimiter", &self.nested_delimiter)
            .field("env", &self.env.as_ref().map(|_| "given"))
            .field(
                "dotenv",
                &self.dotenv.as_ref().map(|d| match d {
                    DotEnvInput::Path(path) => path.display().to_string(),
                    DotEnvInput::Contents(_) => "given as a string".to_owned(),
                }),
            )
            .field("file", &self.file)
            .field("config_env", &self.config_env)
            .field("secrets_dir", &self.secrets_dir)
            .field("sources", &self.sources)
            .finish()
    }
}

impl<T: Settings> Default for Builder<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Settings> Builder<T> {
    /// A builder set up as the struct declares. It is the same as
    /// [`Settings::builder`].
    ///
    /// ```
    /// use sokkel_settings::Builder;
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    ///
    /// let config: Config = Builder::new().no_env().load()?;
    /// assert_eq!(config.port, 8080);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn new() -> Self {
        let schema = T::schema();
        Self {
            schema,
            env_prefix: schema.env_prefix().to_owned(),
            nested_delimiter: schema.nested_delimiter().to_owned(),
            env: None,
            dotenv: schema.dotenv().map(|p| DotEnvInput::Path(p.into())),
            file: schema.config_file().map(|p| (p.into(), false)),
            config_env: schema.config_env().map(str::to_owned),
            secrets_dir: None,
            sources: Source::default_order(),
            marker: PhantomData,
        }
    }

    /// Replaces the prefix of derived variable names, which
    /// `#[settings(env_prefix = "...")]` sets. Names given with
    /// `#[setting(env = "...")]` take no prefix.
    ///
    /// ```
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// // One struct, two services with their own prefixes.
    /// let config = Config::builder()
    ///     .env_prefix("BILLING_")
    ///     .env_vars([("APP_PORT", "1"), ("BILLING_PORT", "9000")])
    ///     .load()?;
    /// assert_eq!(config.port, 9000);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn env_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.env_prefix = prefix.into();
        self
    }

    /// Replaces what joins the parts of a nested key in a variable name.
    /// It is `__` unless `#[settings(nested_delimiter = "...")]` says
    /// otherwise.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    /// use serde::Deserialize;
    ///
    /// #[derive(Deserialize, Settings)]
    /// #[settings(env_prefix = "APP_")]
    /// struct Config {
    ///     #[setting(nested)]
    ///     database: Database,
    /// }
    ///
    /// #[derive(Deserialize, Settings)]
    /// struct Database {
    ///     url: String,
    /// }
    ///
    /// let config = Config::builder()
    ///     .nested_delimiter("_")
    ///     .env_vars([("APP_DATABASE_URL", "postgres://db/app")])
    ///     .load()?;
    /// assert_eq!(config.database.url, "postgres://db/app");
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn nested_delimiter(mut self, delimiter: impl Into<String>) -> Self {
        self.nested_delimiter = delimiter.into();
        self
    }

    /// Reads these variables instead of the process environment. Use it in
    /// tests, so that they never depend on the real environment or change
    /// it.
    ///
    /// ```
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let config = Config::builder().env_vars([("APP_PORT", "9000")]).load()?;
    /// assert_eq!(config.port, 9000);
    ///
    /// // Any iterator of pairs works, such as a map built by a test.
    /// let vars = std::collections::HashMap::from([("APP_PORT".to_owned(), "9001".to_owned())]);
    /// let config = Config::builder().env_vars(vars).load()?;
    /// assert_eq!(config.port, 9001);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn env_vars<K, V>(mut self, vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<String>,
        V: Into<String>,
    {
        self.env = Some(
            vars.into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        );
        self
    }

    /// Reads no environment variables, as if the environment were empty.
    /// It is for tests, and for examples that must not depend on the
    /// machine.
    ///
    /// ```
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let config = Config::builder().no_env().load()?;
    /// assert_eq!(config.port, 8080); // the default, whatever the machine has set
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn no_env(mut self) -> Self {
        self.env = Some(BTreeMap::new());
        self
    }

    /// Reads a `.env` file, with a rank below the config file and the
    /// environment. A missing file is not an error. A malformed file is an
    /// error that names the line. The process environment does not change.
    ///
    /// ```
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let dir = std::env::temp_dir().join(format!("sokkel-settings-dotenv-{}", std::process::id()));
    /// std::fs::create_dir_all(&dir)?;
    /// let path = dir.join(".env");
    /// std::fs::write(&path, "# Local overrides\nAPP_PORT=7000\n")?;
    ///
    /// let config = Config::builder().no_env().dotenv(&path).load()?;
    /// assert_eq!(config.port, 7000);
    ///
    /// // A missing .env file is not an error.
    /// let config = Config::builder().no_env().dotenv(dir.join("absent.env")).load()?;
    /// assert_eq!(config.port, 8080);
    /// # std::fs::remove_dir_all(&dir)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn dotenv(mut self, path: impl Into<PathBuf>) -> Self {
        self.dotenv = Some(DotEnvInput::Path(path.into()));
        self
    }

    /// Reads `.env` entries from a string instead of a file, for tests.
    ///
    /// ```
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let config = Config::builder()
    ///     .no_env()
    ///     .dotenv_contents("export APP_PORT='7000' # quoted, exported, commented\n")
    ///     .load()?;
    /// assert_eq!(config.port, 7000);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn dotenv_contents(mut self, contents: impl Into<String>) -> Self {
        self.dotenv = Some(DotEnvInput::Contents(contents.into()));
        self
    }

    /// Reads no `.env` file, whatever the struct declares.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// #[settings(dotenv = ".env")]
    /// struct Config {
    ///     #[setting(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// // In production, ignore any .env file left lying around.
    /// let config = Config::builder().no_dotenv().no_env().load()?;
    /// assert_eq!(config.port, 8080);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn no_dotenv(mut self) -> Self {
        self.dotenv = None;
        self
    }

    /// Reads this config file, which must exist. Its extension gives its
    /// format: `.toml`, `.yaml` or `.yml`. Each needs its cargo feature.
    ///
    /// ```
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// # #[cfg(feature = "toml")] {
    /// let dir = std::env::temp_dir().join(format!("sokkel-settings-file-{}", std::process::id()));
    /// std::fs::create_dir_all(&dir)?;
    /// let path = dir.join("app.toml");
    /// std::fs::write(&path, "port = 9000\n")?;
    ///
    /// let config = Config::builder().no_env().file(&path).load()?;
    /// assert_eq!(config.port, 9000);
    ///
    /// // A required file that is missing is an error.
    /// let error = Config::builder().no_env().file(dir.join("absent.toml")).load().unwrap_err();
    /// assert!(error.to_string().contains("absent.toml"));
    /// # std::fs::remove_dir_all(&dir)?;
    /// # }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn file(mut self, path: impl Into<PathBuf>) -> Self {
        self.file = Some((path.into(), true));
        self
    }

    /// Reads this config file if it exists. A file that exists but is
    /// malformed is still an error.
    ///
    /// ```
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let config = Config::builder()
    ///     .no_env()
    ///     .optional_file("/nonexistent/app.toml")
    ///     .load()?;
    /// assert_eq!(config.port, 8080);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn optional_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.file = Some((path.into(), false));
        self
    }

    /// Reads no config file, unless the config variable names one.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// #[settings(config_file = "app.toml")]
    /// struct Config {
    ///     #[setting(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// // Ignore the app.toml the struct names, say in a test.
    /// let config = Config::builder().no_file().no_env().load()?;
    /// assert_eq!(config.port, 8080);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn no_file(mut self) -> Self {
        self.file = None;
        self
    }

    /// The variable that names the config file, such as `APP_CONFIG`. It
    /// is read from the environment, or from `.env` if the environment
    /// does not set it. When it is set, its file replaces the one given
    /// with [`file`](Self::file), and must exist.
    /// `#[settings(config_env = "...")]` sets it on the struct.
    ///
    /// ```
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// # #[cfg(feature = "toml")] {
    /// let dir = std::env::temp_dir().join(format!("sokkel-settings-config-env-{}", std::process::id()));
    /// std::fs::create_dir_all(&dir)?;
    /// let staging = dir.join("staging.toml");
    /// std::fs::write(&staging, "port = 9443\n")?;
    ///
    /// let config = Config::builder()
    ///     .optional_file(dir.join("app.toml")) // used when APP_CONFIG is not set
    ///     .config_env("APP_CONFIG")
    ///     .env_vars([("APP_CONFIG", staging.to_str().unwrap())])
    ///     .load()?;
    /// assert_eq!(config.port, 9443);
    /// # std::fs::remove_dir_all(&dir)?;
    /// # }
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn config_env(mut self, var: impl Into<String>) -> Self {
        self.config_env = Some(var.into());
        self
    }

    /// Reads settings from a directory with one file per setting, as
    /// Docker and Kubernetes mount secrets.
    ///
    /// The name of a file is the name of the setting's variable
    /// (`APP_DATABASE__PASSWORD`, or an alias), in any case. The file
    /// holds the value, and a final newline is dropped. A missing
    /// directory is not an error. Its values rank above the config file
    /// and below the environment.
    ///
    /// ```
    /// use sokkel_settings::{Secret, Settings};
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// #[settings(env_prefix = "APP_")]
    /// struct Config {
    ///     api_key: Secret<String>,
    /// }
    ///
    /// let dir = std::env::temp_dir().join(format!("sokkel-settings-secrets-{}", std::process::id()));
    /// std::fs::create_dir_all(&dir)?;
    /// std::fs::write(dir.join("app_api_key"), "s3cr3t\n")?;
    ///
    /// let config = Config::builder().no_env().secrets_dir(&dir).load()?;
    /// assert_eq!(config.api_key.expose(), "s3cr3t");
    /// # std::fs::remove_dir_all(&dir)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn secrets_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.secrets_dir = Some(path.into());
        self
    }

    /// Replaces the sources and their order, lowest first. If you leave a
    /// source out, it is not read.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Settings, Source, Value};
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    ///
    /// let origin = Origin::Custom { name: "pinned".into() };
    /// let mut pinned = Value::map(origin.clone());
    /// pinned.insert("port", Value::string("443", origin));
    ///
    /// // The environment below the pinned layer: the layer has the last word.
    /// let config = Config::builder()
    ///     .sources([Source::Defaults, Source::Env, Source::provider(pinned)])
    ///     .env_vars([("APP_PORT", "9000")])
    ///     .load()?;
    /// assert_eq!(config.port, 443);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn sources(mut self, sources: impl IntoIterator<Item = Source>) -> Self {
        self.sources = sources.into_iter().collect();
        self
    }

    /// Adds a custom provider above every other source. To put it lower,
    /// use [`sources`](Self::sources) with [`Source::provider`].
    /// [`Provider`] says how to write one.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Settings, Value};
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    ///
    /// let origin = Origin::Custom { name: "command line".into() };
    /// let mut flags = Value::map(origin.clone());
    /// flags.insert("port", Value::string("3000", origin));
    ///
    /// let config = Config::builder()
    ///     .env_vars([("APP_PORT", "9000")])
    ///     .provider(flags) // above the environment
    ///     .load()?;
    /// assert_eq!(config.port, 3000);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn provider(mut self, provider: impl Provider + 'static) -> Self {
        self.sources.push(Source::provider(provider));
        self
    }

    /// Reads every source and merges them, but does not deserialize. It
    /// gives the raw tree, with the origin of each value. Use it to debug
    /// where a value comes from, or to give the tree to code of your own.
    ///
    /// ```
    /// use sokkel_settings::Origin;
    /// # use sokkel_settings::Settings;
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let tree = Config::builder().env_vars([("APP_PORT", "9000")]).layers()?;
    /// let port = tree.get("port").unwrap();
    /// assert_eq!(port.as_str(), Some("9000")); // still text: not deserialized yet
    /// assert_eq!(port.origin(), &Origin::Env { var: "APP_PORT".into() });
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn layers(&self) -> Result<Value, Error> {
        self.assemble().map(|a| a.tree)
    }

    /// Loads the settings. It reads and merges the sources, deserializes,
    /// then runs the validator. On failure, the [`Error`] lists every
    /// problem, each with its key and where the value came from.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// #[derive(Debug, serde::Deserialize, Settings)]
    /// #[settings(env_prefix = "APP_")]
    /// struct Config {
    ///     port: u16,
    ///     host: String,
    /// }
    ///
    /// let config = Config::builder()
    ///     .env_vars([("APP_PORT", "9000"), ("APP_HOST", "localhost")])
    ///     .load()?;
    /// assert_eq!((config.port, config.host.as_str()), (9000, "localhost"));
    ///
    /// let error = Config::builder().env_vars([("APP_PORT", "eighty")]).load().unwrap_err();
    /// assert_eq!(
    ///     error.to_string(),
    ///     "cannot load settings, 2 problems:\n\
    ///      \x20 - port: invalid value: string \"eighty\", expected u16 (environment variable APP_PORT)\n\
    ///      \x20 - host: missing; set it in a config file or with APP_HOST"
    /// );
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn load(&self) -> Result<T, Error> {
        let assembled = self.assemble()?;
        match from_tree::<T>(&assembled.tree) {
            Ok(settings) => match settings.validate() {
                Ok(()) => Ok(settings),
                Err(violations) => Err(assembled.violations(violations)),
            },
            Err(first) => {
                // Serde stops at the first error; check each field on its
                // own to report them all.
                let mut checker = Checker::new(&assembled.tree);
                T::__check(&mut checker, &[]);
                let mut errors = checker.errors;
                errors.push(first);
                let mut problems: Vec<Problem> = Vec::new();
                let mut seen = Vec::new();
                for error in errors {
                    let problem = assembled.problem(&error);
                    let shown = problem.to_string();
                    if !seen.contains(&shown) {
                        seen.push(shown);
                        problems.push(problem);
                    }
                }
                Err(Error::new(problems))
            }
        }
    }

    /// Lists every setting with its value (secrets masked), where the
    /// value came from, its variables and its doc, for a `settings`
    /// command. It fails only when a source cannot be read, not on bad
    /// values. Thus it also helps when [`load`](Self::load) fails.
    ///
    /// ```
    /// use sokkel_settings::{Secret, Settings};
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// #[settings(env_prefix = "APP_")]
    /// struct Config {
    ///     /// The port to listen on.
    ///     #[setting(default = 8080)]
    ///     port: u16,
    ///     /// The key for the payments API.
    ///     api_key: Secret<String>,
    /// }
    ///
    /// let listing = Config::builder()
    ///     .env_vars([("APP_API_KEY", "s3cr3t")])
    ///     .explain()?;
    /// assert_eq!(
    ///     listing.to_string(),
    ///     "\
    /// port = 8080
    ///   from default
    ///   env APP_PORT
    ///   The port to listen on.
    ///
    /// api_key = [redacted]
    ///   from environment variable APP_API_KEY
    ///   env APP_API_KEY
    ///   The key for the payments API.
    /// "
    /// );
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn explain(&self) -> Result<Explanation, Error> {
        let assembled = self.assemble()?;
        Ok(Explanation::new(
            self.schema,
            &assembled.leaves,
            &assembled.tree,
        ))
    }

    fn assemble(&self) -> Result<Assembled, Error> {
        let leaves = self.schema.leaves(&self.env_prefix, &self.nested_delimiter);
        let env = self.env_lookup();
        let mut problems = Vec::new();
        let dotenv = if self.sources.iter().any(|s| matches!(s, Source::DotEnv)) {
            self.read_dotenv(&mut problems)
        } else {
            None
        };

        // A setting's value is replaced whole by a higher source; only the
        // tables of nested structs merge. Merging inside a value would mix
        // two enum variants, or two sources' entries of one map.
        let whole: HashSet<String> = leaves.iter().map(Leaf::key).collect();
        let mut tree = Value::map(Origin::Default);
        for source in &self.sources {
            match source {
                Source::Defaults => {
                    merge(
                        &mut tree,
                        defaults(self.schema, &leaves, &mut problems),
                        &whole,
                    );
                }
                Source::DotEnv => {
                    if let Some(vars) = &dotenv {
                        merge(&mut tree, vars.layer(&leaves), &whole);
                    }
                }
                Source::File => {
                    if let Some(file) = self.read_file(&env, dotenv.as_ref(), &mut problems) {
                        merge(&mut tree, file, &whole);
                    }
                }
                Source::SecretsDir => {
                    if let Some(dir) = &self.secrets_dir {
                        merge(&mut tree, secrets(dir, &leaves, &mut problems), &whole);
                    }
                }
                Source::Env => merge(&mut tree, env.layer(&leaves), &whole),
                Source::Provider(provider) => match provider.provide() {
                    Ok(value) if matches!(value.kind(), ValueKind::Map(_)) => {
                        merge(&mut tree, value, &whole);
                    }
                    Ok(value) => problems.push(Problem::Provider {
                        name: provider.name(),
                        message: format!("gave {} instead of a map", value.describe()),
                    }),
                    Err(message) => problems.push(Problem::Provider {
                        name: provider.name(),
                        message,
                    }),
                },
            }
        }
        // A nested struct with a serde default that no source set anything
        // in is taken out again, so serde's default applies rather than
        // one built from its fields' defaults.
        for path in self.schema.defaulted_nested_paths() {
            if tree.get_path(&path).is_some_and(Value::only_defaults) {
                tree.remove_path(&path);
            }
        }
        if problems.is_empty() {
            Ok(Assembled {
                tree,
                leaves,
                secret_keys: self.schema.secret_keys(),
            })
        } else {
            Err(Error::new(problems))
        }
    }

    fn env_lookup(&self) -> Vars {
        let entries: Vec<(String, String, Origin)> = match &self.env {
            Some(vars) => vars
                .iter()
                .map(|(k, v)| (k.clone(), v.clone(), Origin::Env { var: k.clone() }))
                .collect(),
            None => std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .map(|(k, v)| {
                    let origin = Origin::Env { var: k.clone() };
                    (k, v, origin)
                })
                .collect(),
        };
        Vars::new(entries)
    }

    fn read_dotenv(&self, problems: &mut Vec<Problem>) -> Option<Vars> {
        let (path, text) = match self.dotenv.as_ref()? {
            DotEnvInput::Contents(text) => (None, text.clone()),
            DotEnvInput::Path(path) => match std::fs::read_to_string(path) {
                Ok(text) => (Some(path.clone()), text),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
                Err(e) => {
                    problems.push(Problem::Read {
                        path: path.clone(),
                        error: Arc::new(e),
                    });
                    return None;
                }
            },
        };
        match dotenv::parse(&text) {
            Ok(entries) => Some(Vars::new(entries.into_iter().map(|e| {
                let origin = Origin::DotEnv {
                    path: path.clone(),
                    var: e.key.clone(),
                    line: e.line,
                };
                (e.key, e.value, origin)
            }))),
            Err(errors) => {
                problems.extend(errors.into_iter().map(|e| Problem::Syntax {
                    path: path.clone(),
                    line: Some(e.line),
                    message: e.message,
                }));
                None
            }
        }
    }

    fn read_file(
        &self,
        env: &Vars,
        dotenv: Option<&Vars>,
        problems: &mut Vec<Problem>,
    ) -> Option<Value> {
        let named = self.config_env.as_ref().and_then(|var| {
            let (value, _) = env.get(var).or_else(|| dotenv?.get(var))?;
            (!value.trim().is_empty()).then(|| (PathBuf::from(value.trim()), var.clone()))
        });
        let (path, required, via) = if let Some((path, var)) = named {
            (path, true, Some(var))
        } else {
            let (path, required) = self.file.clone()?;
            (path, required, None)
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if required {
                    problems.push(Problem::NotFound { path, via });
                }
                return None;
            }
            Err(e) => {
                problems.push(Problem::Read {
                    path,
                    error: Arc::new(e),
                });
                return None;
            }
        };
        let Some(format) = Format::from_path(&path) else {
            problems.push(Problem::UnknownFormat { path });
            return None;
        };
        match format.parse(&text, &path) {
            Ok(value) => Some(value),
            Err(problem) => {
                problems.push(problem);
                None
            }
        }
    }
}

/// Lays `upper` over `tree`, replacing settings whole.
fn merge(tree: &mut Value, upper: Value, whole: &HashSet<String>) {
    tree.merge_where(upper, &mut Vec::new(), &|path| {
        whole.contains(&path.join("."))
    });
}

/// The defaults layer.
fn defaults(schema: &Schema, leaves: &[Leaf], problems: &mut Vec<Problem>) -> Value {
    let mut layer = Value::map(Origin::Default);
    // Every nested struct gets its table, so one whose fields may all be
    // absent loads without a source naming it.
    for path in schema.nested_paths() {
        layer.insert_path(&path, Value::map(Origin::Default));
    }
    for leaf in leaves {
        match leaf.field.default_value() {
            Some(Ok(value)) => layer.insert_path(&leaf.path, value),
            Some(Err(e)) => problems.push(Problem::Value {
                key: leaf.key(),
                origin: Some(Origin::Default),
                message: if leaf.secret {
                    "the default cannot be used (details hidden: the setting is secret)".into()
                } else {
                    format!("the default cannot be used: {e}")
                },
            }),
            None => {}
        }
    }
    layer
}

/// The secrets-directory layer.
fn secrets(dir: &Path, leaves: &[Leaf], problems: &mut Vec<Problem>) -> Value {
    let mut layer = Value::map(Origin::Default);
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return layer,
        Err(e) => {
            problems.push(Problem::Read {
                path: dir.to_owned(),
                error: Arc::new(e),
            });
            return layer;
        }
    };
    let mut files: HashMap<String, PathBuf> = HashMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if let (Some(name), true) = (
            entry.file_name().to_str().map(str::to_uppercase),
            path.is_file(),
        ) {
            files.insert(name, path);
        }
    }
    for leaf in leaves {
        let Some(path) = leaf.env.iter().find_map(|v| files.get(&v.to_uppercase())) else {
            continue;
        };
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let text = text
                    .strip_suffix("\r\n")
                    .or_else(|| text.strip_suffix('\n'))
                    .unwrap_or(&text);
                let origin = Origin::SecretFile { path: path.clone() };
                layer.insert_path(&leaf.path, Value::string(text, origin));
            }
            Err(e) => problems.push(Problem::Read {
                path: path.clone(),
                error: Arc::new(e),
            }),
        }
    }
    layer
}

/// Variables by name, found exactly or, failing that, ignoring case.
struct Vars {
    by_name: BTreeMap<String, (String, Origin)>,
    folded: HashMap<String, String>,
}

impl Vars {
    fn new(entries: impl IntoIterator<Item = (String, String, Origin)>) -> Self {
        let mut by_name = BTreeMap::new();
        for (name, value, origin) in entries {
            by_name.insert(name, (value, origin));
        }
        let mut folded: HashMap<String, String> = HashMap::new();
        for name in by_name.keys() {
            let upper = name.to_uppercase();
            let exact = *name == upper;
            match folded.get(&upper) {
                Some(_) if !exact => {}
                _ => {
                    folded.insert(upper, name.clone());
                }
            }
        }
        Self { by_name, folded }
    }

    fn get(&self, name: &str) -> Option<&(String, Origin)> {
        self.by_name.get(name).or_else(|| {
            let exact = self.folded.get(&name.to_uppercase())?;
            self.by_name.get(exact)
        })
    }

    /// The layer these variables make: for each setting, the first of its
    /// names that is set.
    fn layer(&self, leaves: &[Leaf]) -> Value {
        let mut layer = Value::map(Origin::Default);
        for leaf in leaves {
            if let Some((value, origin)) = leaf.env.iter().find_map(|name| self.get(name)) {
                layer.insert_path(&leaf.path, Value::string(value.clone(), origin.clone()));
            }
        }
        layer
    }
}

/// Whether `key` is `outer` or lies inside it.
fn within(key: &str, outer: &str) -> bool {
    key == outer
        || key
            .strip_prefix(outer)
            .is_some_and(|rest| rest.starts_with(['.', '[']))
}

/// The merged tree and the settings it is for.
struct Assembled {
    tree: Value,
    leaves: Vec<Leaf>,
    secret_keys: Vec<String>,
}

impl Assembled {
    /// The setting a key belongs to: the leaf itself or one it is inside.
    fn leaf_for(&self, key: &str) -> Option<&Leaf> {
        self.leaves.iter().find(|leaf| within(key, &leaf.key()))
    }

    fn problem(&self, error: &DeError) -> Problem {
        let key = error.key();
        let leaf = self.leaf_for(&key);
        // A secret's message is built without its value, rather than
        // scrubbed afterwards: serde may have escaped the value. Its key
        // stops at the setting, since keys below it (of a map) are data.
        // Beneath a secret, the key is cut back to the setting, or to the
        // secret struct when no setting matches (an unknown field).
        let secret = self
            .secret_keys
            .iter()
            .find(|secret| within(&key, secret))
            .map(|secret| leaf.map_or_else(|| secret.clone(), Leaf::key));
        if error.is_missing() {
            match (&secret, leaf) {
                (Some(shown), Some(leaf)) if key != leaf.key() => {
                    return Problem::Value {
                        key: shown.clone(),
                        origin: None,
                        message: "a field inside it is missing (details hidden: the setting \
                                  is secret)"
                            .into(),
                    };
                }
                _ => {
                    return Problem::Missing {
                        env: leaf.map_or_else(Vec::new, |l| l.env.clone()),
                        key,
                    };
                }
            }
        }
        let (key, message) = match secret {
            Some(shown) => (shown, error.hidden_message()),
            None => (key, error.message()),
        };
        Problem::Value {
            key,
            origin: error.origin.as_deref().cloned(),
            message,
        }
    }

    fn violations(&self, violations: Violations) -> Error {
        let problems = violations
            .into_iter()
            .map(|v| {
                let origin = self
                    .tree
                    .get(&v.key)
                    .filter(|value| !matches!(value.kind(), ValueKind::Map(_)))
                    .map(|value| value.origin().clone());
                Problem::Invalid {
                    key: v.key,
                    origin,
                    message: v.message,
                }
            })
            .collect();
        Error::new(problems)
    }
}

/// Deserializes each field on its own, so every bad or missing value is
/// reported, not only the first. The derive calls it; you do not need to.
#[doc(hidden)]
pub struct Checker<'a> {
    root: &'a Value,
    errors: Vec<DeError>,
}

impl<'a> Checker<'a> {
    fn new(root: &'a Value) -> Self {
        Self {
            root,
            errors: Vec::new(),
        }
    }

    /// Whether the tree has a value at `path`.
    #[must_use]
    pub fn present(&self, path: &[&str]) -> bool {
        self.root.get_path(path).is_some()
    }

    /// Checks the field at `path`.
    pub fn field<F: serde::de::DeserializeOwned>(&mut self, path: &[&str], may_be_absent: bool) {
        match self.root.get_path(path) {
            Some(value) => {
                if let Err(e) = F::deserialize(crate::de::ValueDe::new(value, path)) {
                    self.errors.push(e);
                }
            }
            None if may_be_absent => {}
            None => {
                if F::deserialize(crate::de::Missing).is_err() {
                    self.errors.push(DeError::missing_at(path));
                }
            }
        }
    }
}
