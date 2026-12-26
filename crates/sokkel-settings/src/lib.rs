//! Typed settings for Rust programs, on the model of Python's
//! [pydantic-settings](https://docs.pydantic.dev/latest/concepts/pydantic_settings/).
//!
//! Derive [`Settings`](derive@Settings) on a serde struct.
//! [`Settings::load`] fills it from defaults, a `.env` file, a TOML or
//! YAML file, a secrets directory and environment variables.
//!
//! Every value keeps a record of where it came from. Thus an error says
//! which variable, or which line of which file, holds the bad value. A
//! `settings` command can list each setting with its source.
//!
//! - [Quick start](#quick-start)
//! - [Where values come from](#where-values-come-from)
//! - [Sources](#sources): [defaults](#defaults), [`.env` files](#env-files),
//!   [TOML files](#toml-files), [YAML files](#yaml-files),
//!   [the secrets directory](#the-secrets-directory),
//!   [environment variables](#environment-variables),
//!   [custom providers](#custom-providers),
//!   [choosing and ordering sources](#choosing-and-ordering-sources)
//! - [Nested settings](#nested-settings)
//! - [Variable names and aliases](#variable-names-and-aliases)
//! - [Secrets](#secrets)
//! - [Validation](#validation)
//! - [Listing the settings](#listing-the-settings)
//! - [Example files](#example-files)
//! - [Errors](#errors)
//! - [Testing](#testing)
//! - [Moving from environment-only configuration](#moving-from-environment-only-configuration)
//! - [Attributes](#attributes)
//! - [Features](#features)
//!
//! Runnable programs for each topic are in the crate's `examples/`
//! directory. Run one with `cargo run --example basic`. The others are
//! `nested`, `secrets`, `validation`, `yaml`, `layered`, `explain`,
//! `provider` and `testing`.
//!
//! # Quick start
//!
//! ```
//! use sokkel_settings::Settings;
//! use serde::Deserialize;
//!
//! /// Settings for a small web service.
//! #[derive(Debug, Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     /// The port to listen on.
//!     #[setting(default = 8080)]
//!     port: u16,
//!     /// Where the database is.
//!     database_url: String,
//! }
//!
//! // A program calls `Config::load()?`, which reads the process
//! // environment. Here the variables are passed in, as tests do.
//! let config = Config::builder()
//!     .env_vars([("APP_DATABASE_URL", "postgres://localhost/app")])
//!     .load()?;
//!
//! assert_eq!(config.port, 8080);
//! assert_eq!(config.database_url, "postgres://localhost/app");
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! In a program:
//!
//! ```no_run
//! # use sokkel_settings::Settings;
//! # #[derive(Debug, serde::Deserialize, Settings)]
//! # #[settings(env_prefix = "APP_")]
//! # struct Config { #[setting(default = 8080)] port: u16 }
//! fn main() -> Result<(), sokkel_settings::Error> {
//!     let config = Config::load()?;
//!     println!("listening on port {}", config.port);
//!     Ok(())
//! }
//! ```
//!
//! # Where values come from
//!
//! [`Settings::load`] merges these sources, lowest precedence first. Each
//! one overrides the ones above it:
//!
//! | | Source | Set with | Why it ranks here |
//! |---|---|---|---|
//! | 1 | Defaults | `#[setting(default = ...)]` | In the code, documented, always there: the lowest rank |
//! | 2 | `.env` file | `#[settings(dotenv = ".env")]`, [`Builder::dotenv`] | For the convenience of a developer. It only fills gaps, so it never overrides what a deployment sets |
//! | 3 | Config file | `#[settings(config_file = "app.toml")]`, [`Builder::file`] | Shared settings, often committed. `config_env` gives a file per environment |
//! | 4 | Secrets directory | [`Builder::secrets_dir`] | The deployment mounts it (Docker, Kubernetes). A committed file must not override it |
//! | 5 | Environment variables | the process environment, [`Builder::env_vars`] | The most specific, set per process. An operator can override anything and does not edit a file |
//!
//! A higher source replaces the whole value of a setting, lists and maps
//! included. Only the tables of nested structs merge key by key. Thus a
//! file can set `database.url` while the environment sets
//! `database.password`.
//!
//! ```
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     #[setting(default = 8080)]
//!     port: u16,
//!     #[setting(default = String::from("info"))]
//!     log_level: String,
//! }
//!
//! let config = Config::builder()
//!     .dotenv_contents("APP_PORT=7000\nAPP_LOG_LEVEL=debug\n")
//!     .env_vars([("APP_PORT", "9000")])
//!     .load()?;
//! assert_eq!(config.port, 9000); // the environment beats .env
//! assert_eq!(config.log_level, "debug"); // .env beats the default
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! The secrets directory is above the config file, but not in
//! pydantic-settings. The reason is in the table: files are usually
//! committed, and the deployment mounts secrets.
//!
//! # Sources
//!
//! ## Defaults
//!
//! `#[setting(default = expr)]` gives a value, of the field's type.
//! `#[setting(default)]` uses the type's `Default`. An `Option` needs no
//! default: it is `None` when no source sets it. Serde's own
//! `#[serde(default)]` also works.
//!
//! ```
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Config {
//!     #[setting(default = 8080)]
//!     port: u16,
//!     #[setting(default)]
//!     verbose: bool,
//!     #[setting(default = vec!["en".to_owned(), "nb".to_owned()])]
//!     languages: Vec<String>,
//!     #[setting(default = Self::default_host())]
//!     host: String,
//!     log_file: Option<String>,
//! }
//!
//! impl Config {
//!     fn default_host() -> String {
//!         "0.0.0.0".into()
//!     }
//! }
//!
//! let config = Config::builder().no_env().load()?;
//! assert_eq!(config.port, 8080);
//! assert!(!config.verbose);
//! assert_eq!(config.languages, ["en", "nb"]);
//! assert_eq!(config.host, "0.0.0.0");
//! assert_eq!(config.log_file, None);
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! ## `.env` files
//!
//! A `.env` file fills gaps below the config file and the environment.
//! This crate parses it and never writes it into the process environment.
//! Thus child processes and other code do not see its values.
//!
//! It supports:
//!
//! - comments
//! - `export`
//! - unquoted values (a `#` after a space starts a comment)
//! - single quotes (the text is literal)
//! - double quotes (with `\n`, `\t`, `\"` and `\\` escapes)
//! - quoted values over several lines
//!
//! `$VARIABLES` are not expanded.
//!
//! ```
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     name: String,
//!     greeting: String,
//!     #[setting(default = 8080)]
//!     port: u16,
//! }
//!
//! let config = Config::builder()
//!     .no_env()
//!     .dotenv_contents(
//!         "# Local development\n\
//!          export APP_NAME='my service'\n\
//!          APP_GREETING=\"hello\\nworld\"\n\
//!          APP_PORT=7000 # a comment\n",
//!     )
//!     .load()?;
//! assert_eq!(config.name, "my service");
//! assert_eq!(config.greeting, "hello\nworld");
//! assert_eq!(config.port, 7000);
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! A program names the file with `#[settings(dotenv = ".env")]` or
//! [`Builder::dotenv`]. A missing file is not an error. A malformed file
//! is an error that names the line.
//!
//! ## TOML files
//!
//! With the `toml` feature (on by default), a `.toml` file is read. Tables
//! are nested settings. [`Builder::file`] names a file that must exist.
//! [`Builder::optional_file`] or `#[settings(config_file = "...")]` names
//! a file that can be missing.
//!
//! ```
//! # #[cfg(feature = "toml")] {
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Config {
//!     #[setting(default = 8080)]
//!     port: u16,
//!     #[setting(nested)]
//!     database: Database,
//! }
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Database {
//!     url: String,
//!     #[setting(default = 5)]
//!     pool: u32,
//! }
//!
//! # let dir = std::env::temp_dir().join(format!("sokkel-settings-guide-toml-{}", std::process::id()));
//! # std::fs::create_dir_all(&dir)?;
//! let path = dir.join("app.toml");
//! std::fs::write(
//!     &path,
//!     r#"
//! port = 9000
//!
//! [database]
//! url = "postgres://db.internal/app"
//! pool = 20
//! "#,
//! )?;
//!
//! let config = Config::builder().no_env().file(&path).load()?;
//! assert_eq!(config.port, 9000);
//! assert_eq!(config.database.url, "postgres://db.internal/app");
//! assert_eq!(config.database.pool, 20);
//! # std::fs::remove_dir_all(&dir)?;
//! # }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! `config_env` names a variable. When it is set, it points at the file to
//! read instead. Thus one binary can have a file per environment. See
//! [`Builder::config_env`].
//!
//! ## YAML files
//!
//! With the `yaml` feature (on by default), `.yaml` and `.yml` files are
//! read the same way. The extension picks the format. The document must be
//! a mapping. An empty file counts as an empty mapping.
//!
//! ```
//! # #[cfg(feature = "yaml")] {
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Config {
//!     #[setting(default = 8080)]
//!     port: u16,
//!     upstreams: Vec<String>,
//! }
//!
//! # let dir = std::env::temp_dir().join(format!("sokkel-settings-guide-yaml-{}", std::process::id()));
//! # std::fs::create_dir_all(&dir)?;
//! let path = dir.join("app.yaml");
//! std::fs::write(&path, "port: 9000\nupstreams:\n  - a.internal\n  - b.internal\n")?;
//!
//! let config = Config::builder().no_env().file(&path).load()?;
//! assert_eq!(config.port, 9000);
//! assert_eq!(config.upstreams, ["a.internal", "b.internal"]);
//! # std::fs::remove_dir_all(&dir)?;
//! # }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! ## The secrets directory
//!
//! [`Builder::secrets_dir`] reads one file per setting, as Docker
//! (`/run/secrets`) and Kubernetes mount secrets. The name of a file is
//! the name of the setting's variable, in any case. Its content is the
//! value, without one final newline. A missing directory is not an error.
//!
//! ```
//! use sokkel_settings::{Secret, Settings};
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     #[setting(nested)]
//!     database: Database,
//! }
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Database {
//!     password: Secret<String>,
//! }
//!
//! # let dir = std::env::temp_dir().join(format!("sokkel-settings-guide-secrets-{}", std::process::id()));
//! # std::fs::create_dir_all(&dir)?;
//! std::fs::write(dir.join("app_database__password"), "hunter2\n")?;
//!
//! let config = Config::builder().no_env().secrets_dir(&dir).load()?;
//! assert_eq!(config.database.password.expose(), "hunter2");
//! # std::fs::remove_dir_all(&dir)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! ## Environment variables
//!
//! The variable of a setting is the prefix, then its key path in upper
//! case, joined by the nested delimiter. `port` is `APP_PORT`, and
//! `database.url` is `APP_DATABASE__URL`. Names match in any case.
//!
//! Variables are text, converted to the type of the field:
//!
//! - numbers
//! - booleans from `true`/`false`, `yes`/`no`, `on`/`off` and `1`/`0`
//! - lists from `a, b` or `[a, b]`
//! - maps from `{ key = value }` (or `key: value`)
//! - enums from a variant's name, or `{ Variant = value }` for one with
//!   data
//!
//! The conversion follows the type of the field, so the type must say what
//! it expects. Some types take any value, such as an `#[serde(untagged)]`
//! enum or `serde_json::Value`. Such a type gets the text of the variable
//! as a string. Set such a setting from a file instead.
//!
//! ```
//! use std::collections::BTreeMap;
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, PartialEq, serde::Deserialize)]
//! #[serde(rename_all = "lowercase")]
//! enum Level {
//!     Info,
//!     Debug,
//! }
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     port: u16,
//!     verbose: bool,
//!     hosts: Vec<String>,
//!     weights: BTreeMap<String, u8>,
//!     level: Level,
//! }
//!
//! let config = Config::builder()
//!     .env_vars([
//!         ("APP_PORT", "9000"),
//!         ("app_verbose", "yes"), // any case
//!         ("APP_HOSTS", "a.internal, b.internal"),
//!         ("APP_WEIGHTS", "{ a = 1, b = 2 }"),
//!         ("APP_LEVEL", "debug"),
//!     ])
//!     .load()?;
//! assert_eq!(config.port, 9000);
//! assert!(config.verbose);
//! assert_eq!(config.hosts, ["a.internal", "b.internal"]);
//! assert_eq!(config.weights["b"], 2);
//! assert_eq!(config.level, Level::Debug);
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! ## Custom providers
//!
//! A [`Provider`] adds a source of your own: a vault, a database, or
//! parsed command-line flags. It returns a [`Value`] tree whose nodes
//! carry an [`Origin`]. A [`Value`] is itself a provider.
//!
//! ```
//! use sokkel_settings::{Origin, Provider, Settings, Value};
//!
//! /// Flags parsed from the command line by whatever parser the program uses.
//! struct Flags {
//!     port: Option<u16>,
//! }
//!
//! impl Provider for Flags {
//!     fn name(&self) -> String {
//!         "command line".into()
//!     }
//!
//!     fn provide(&self) -> Result<Value, String> {
//!         let origin = Origin::Custom { name: "--port".into() };
//!         let mut root = Value::map(origin.clone());
//!         if let Some(port) = self.port {
//!             let value = Value::from_serialize(&port, &origin).map_err(|e| e.to_string())?;
//!             root.insert("port", value);
//!         }
//!         Ok(root)
//!     }
//! }
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     #[setting(default = 8080)]
//!     port: u16,
//! }
//!
//! // Added with `provider`, it ranks above everything else.
//! let config = Config::builder()
//!     .env_vars([("APP_PORT", "9000")])
//!     .provider(Flags { port: Some(3000) })
//!     .load()?;
//! assert_eq!(config.port, 3000);
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! ## Choosing and ordering sources
//!
//! [`Builder::sources`] replaces the list of [`Source`]s, lowest first. If
//! you leave a source out, it is not read. [`Source::provider`] puts a
//! provider at any position.
//!
//! ```
//! use sokkel_settings::{Settings, Source};
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     #[setting(default = 8080)]
//!     port: u16,
//! }
//!
//! // Defaults and the environment only: no files of any kind.
//! let config = Config::builder()
//!     .sources([Source::Defaults, Source::Env])
//!     .env_vars([("APP_PORT", "9000")])
//!     .load()?;
//! assert_eq!(config.port, 9000);
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! # Nested settings
//!
//! A field marked `#[setting(nested)]` holds a struct that derives
//! [`Settings`](derive@Settings) itself. It is a table in a file, and a
//! key prefix in variable names. `__` joins the parts of a variable name,
//! unless `#[settings(nested_delimiter = "...")]` says otherwise. Nested
//! structs can have any depth, and keep their own defaults and validators.
//!
//! ```
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     #[setting(nested)]
//!     database: Database,
//! }
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Database {
//!     url: String,
//!     #[setting(nested)]
//!     pool: Pool,
//! }
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Pool {
//!     #[setting(default = 5)]
//!     size: u32,
//!     #[setting(default = 30)]
//!     timeout_seconds: u64,
//! }
//!
//! let config = Config::builder()
//!     .env_vars([
//!         ("APP_DATABASE__URL", "postgres://db/app"),
//!         ("APP_DATABASE__POOL__SIZE", "20"),
//!     ])
//!     .load()?;
//! assert_eq!(config.database.url, "postgres://db/app");
//! assert_eq!(config.database.pool.size, 20);
//! assert_eq!(config.database.pool.timeout_seconds, 30);
//!
//! // A delimiter of your own:
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "SVC.", nested_delimiter = ".")]
//! struct Dotted {
//!     #[setting(nested)]
//!     database: Database,
//! }
//!
//! let dotted = Dotted::builder()
//!     .env_vars([("SVC.DATABASE.URL", "postgres://db/svc")])
//!     .load()?;
//! assert_eq!(dotted.database.url, "postgres://db/svc");
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! A nested field can have `#[serde(default)]` or
//! `#[serde(default = "path")]`. It takes that whole default when no
//! source sets anything inside it.
//!
//! # Variable names and aliases
//!
//! `#[setting(env = "NAME")]` replaces the derived variable name of a
//! setting, prefix included. Use it for names that other programs share,
//! such as `DATABASE_URL`.
//!
//! `#[setting(alias = "NAME")]` adds more names, read when the earlier
//! ones are not set. Use it for names that you retire. The first name that
//! is set is used.
//!
//! ```
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     #[setting(env = "DATABASE_URL", alias = "PG_URL", alias = "POSTGRES_URL")]
//!     database_url: String,
//!     #[setting(alias = "PORT")]
//!     port: u16,
//! }
//!
//! let config = Config::builder()
//!     .env_vars([("POSTGRES_URL", "postgres://old"), ("PG_URL", "postgres://older"), ("PORT", "80")])
//!     .load()?;
//! assert_eq!(config.database_url, "postgres://older"); // PG_URL comes before POSTGRES_URL
//! assert_eq!(config.port, 80); // APP_PORT is not set, so the alias is read
//!
//! let names = Config::builder().no_env().explain()?.get("database_url").unwrap().env.clone();
//! assert_eq!(names, ["DATABASE_URL", "PG_URL", "POSTGRES_URL"]);
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! Names in files are serde's: `#[serde(rename = "...")]` and
//! `#[serde(rename_all = "...")]` change both the file key and the derived
//! variable name.
//!
//! # Secrets
//!
//! [`Secret<T>`](Secret) prints `[redacted]` in `Debug` and `Display`.
//! [`Secret::expose`] gives the value. Fields of type `Secret<T>` or
//! `Option<Secret<T>>`, aliases included, are also masked in the listing
//! and in error messages. `#[setting(secret)]` does the same for a field
//! of another type, or for every setting in a nested struct.
//!
//! ```
//! use sokkel_settings::{Secret, Settings};
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     api_key: Secret<String>,
//!     #[setting(secret)]
//!     pin: u16,
//!     #[setting(nested, secret)]
//!     signing: Signing,
//! }
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Signing {
//!     key_id: String,
//!     key: String,
//! }
//!
//! let config = Config::builder()
//!     .env_vars([
//!         ("APP_API_KEY", "s3cr3t"),
//!         ("APP_PIN", "1234"),
//!         ("APP_SIGNING__KEY_ID", "k1"),
//!         ("APP_SIGNING__KEY", "-----BEGIN PRIVATE KEY-----"),
//!     ])
//!     .load()?;
//! assert_eq!(config.api_key.expose(), "s3cr3t");
//! assert_eq!(format!("{:?}", config.api_key), "Secret([redacted])");
//!
//! // Errors leave the value out.
//! let error = Config::builder()
//!     .env_vars([("APP_API_KEY", "s3cr3t"), ("APP_PIN", "open-sesame")])
//!     .load()
//!     .unwrap_err();
//! assert!(!error.to_string().contains("open-sesame"));
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! No error message that the crate writes contains the value of a secret.
//! Messages from your own validator are shown as written. In them, say
//! what is wrong, but do not repeat the value.
//!
//! # Validation
//!
//! `#[settings(validate = path)]` names a function,
//! `fn(&Self) -> Result<(), Violations>`. It runs after every value has
//! its type. It records each problem against a key with [`Violations`].
//! The loader adds where the value came from, and reports all the
//! problems. Validators of nested structs run too, and their keys are put
//! under the key of the field.
//!
//! ```
//! use sokkel_settings::{Settings, Violations};
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_", validate = check)]
//! struct Config {
//!     #[setting(default = 8080)]
//!     port: u16,
//!     #[setting(default = 4)]
//!     workers: u8,
//!     tls_cert: Option<String>,
//!     tls_key: Option<String>,
//! }
//!
//! fn check(config: &Config) -> Result<(), Violations> {
//!     let mut v = Violations::new();
//!     v.check(config.port >= 1024, "port", "must be 1024 or above");
//!     v.check(config.workers > 0, "workers", "must be at least 1");
//!     if config.tls_cert.is_some() != config.tls_key.is_some() {
//!         v.add("tls_key", "must be set together with tls_cert");
//!     }
//!     v.into_result()
//! }
//!
//! let error = Config::builder()
//!     .env_vars([("APP_PORT", "80"), ("APP_TLS_CERT", "cert.pem")])
//!     .load()
//!     .unwrap_err();
//! assert_eq!(
//!     error.to_string(),
//!     "cannot load settings, 2 problems:\n\
//!      \x20 - port: must be 1024 or above (environment variable APP_PORT)\n\
//!      \x20 - tls_key: must be set together with tls_cert"
//! );
//! ```
//!
//! # Listing the settings
//!
//! [`Builder::explain`] lists every setting with:
//!
//! - its value (secrets masked)
//! - where the value came from
//! - the variables that set it
//! - its doc
//!
//! After them come any keys that a file set and that no setting reads. It
//! does not deserialize, so it works also when the load fails. Print it
//! from a `settings` subcommand.
//!
//! ```
//! use sokkel_settings::{Secret, Settings};
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     /// The port to listen on.
//!     #[setting(default = 8080)]
//!     port: u16,
//!     /// Where the database is.
//!     #[setting(env = "DATABASE_URL")]
//!     database_url: String,
//!     /// The key for the payments API.
//!     api_key: Secret<String>,
//! }
//!
//! let listing = Config::builder()
//!     .env_vars([("APP_PORT", "9000"), ("APP_API_KEY", "s3cr3t")])
//!     .explain()?;
//! assert_eq!(
//!     listing.to_string(),
//!     "\
//! port = 9000
//!   from environment variable APP_PORT
//!   env APP_PORT
//!   The port to listen on.
//!
//! database_url is not set
//!   env DATABASE_URL
//!   Where the database is.
//!
//! api_key = [redacted]
//!   from environment variable APP_API_KEY
//!   env APP_API_KEY
//!   The key for the payments API.
//! "
//! );
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! You can also read the [`Explanation`] entry by entry, for a JSON
//! endpoint or a table of your own.
//!
//! # Example files
//!
//! The struct can write its own example files, so they always agree with
//! the code:
//!
//! - [`Settings::template`] writes TOML.
//! - [`Settings::template_for`] writes TOML or YAML.
//! - [`Settings::env_template`] writes a `.env` file.
//!
//! Each has every setting with its doc and the variables that set it. It
//! shows the default of the setting, or a placeholder marked `Required.`,
//! `Optional.` or secret. The value of a secret is never written.
//!
//! Settings are commented out with a bare `#`, and explanations with `# `,
//! as in `sshd_config`. The file loads as the defaults do. If you remove
//! the `#` before a setting, it has the value that it shows, and you can
//! edit it:
//!
//! ```
//! use sokkel_settings::{Format, Secret, Settings};
//!
//! /// Settings for the billing service.
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     /// The port to listen on.
//!     #[setting(default = 8080)]
//!     port: u16,
//!     /// The key for the payments API.
//!     api_key: Secret<String>,
//!     /// The database.
//!     #[setting(nested)]
//!     database: Database,
//! }
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Database {
//!     /// Where the database is.
//!     #[setting(alias = "DATABASE_URL")]
//!     url: String,
//!     /// How many connections to keep.
//!     #[setting(default = 5)]
//!     pool: u32,
//! }
//!
//! assert_eq!(
//!     Config::template(),
//!     r#"# Settings for the billing service.
//!
//! ## The port to listen on.
//! ## Environment: APP_PORT
//! #port = 8080
//!
//! ## The key for the payments API.
//! ## Environment: APP_API_KEY
//! ## Secret: better set through the environment or a secrets directory.
//! #api_key = ""
//!
//! ## The database.
//! [database]
//!
//! ## Where the database is.
//! ## Environment: APP_DATABASE__URL, DATABASE_URL
//! ## Required.
//! #url = ""
//!
//! ## How many connections to keep.
//! ## Environment: APP_DATABASE__POOL
//! #pool = 5
//! "#
//! );
//!
//! // The same settings as YAML, and as variables for a .env file.
//! assert!(Config::template_for(Format::Yaml).contains("database:\n  # Where the database is."));
//! assert!(Config::env_template().contains("# Also read: DATABASE_URL\n# Required.\n#APP_DATABASE__URL=\n"));
//! ```
//!
//! Commit the generated files to the repository and compare them in a
//! test. Then CI fails if a change to the settings does not update them:
//!
//! ```no_run
//! # use sokkel_settings::Settings;
//! # #[derive(serde::Deserialize, Settings)]
//! # struct Config { #[setting(default = 8080)] port: u16 }
//! use sokkel_settings::Format;
//!
//! #[test]
//! fn example_files_are_current() {
//!     let files = [
//!         ("app.example.toml", Config::template()),
//!         ("app.example.yaml", Config::template_for(Format::Yaml)),
//!         (".env.example", Config::env_template()),
//!     ];
//!     for (path, written) in files {
//!         if std::env::var_os("UPDATE_EXAMPLES").is_some() {
//!             std::fs::write(path, &written).unwrap();
//!         }
//!         let checked_in = std::fs::read_to_string(path).unwrap_or_default();
//!         assert!(checked_in == written, "{path} is out of date: run the tests with UPDATE_EXAMPLES=1");
//!     }
//! }
//! ```
//!
//! # Errors
//!
//! [`Error`] lists every problem in one report, not only the first. A
//! problem is a bad or missing value, or a source that could not be read.
//! Each names the key and where the value came from: a file and line, a
//! variable, a `.env` entry, a secret file or a provider.
//!
//! ```
//! # #[cfg(feature = "toml")] {
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     port: u16,
//!     #[setting(nested)]
//!     database: Database,
//! }
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Database {
//!     url: String,
//!     #[setting(default = 5)]
//!     pool: u32,
//! }
//!
//! # let dir = std::env::temp_dir().join(format!("sokkel-settings-guide-errors-{}", std::process::id()));
//! # std::fs::create_dir_all(&dir)?;
//! let path = dir.join("app.toml");
//! std::fs::write(&path, "port = 80\n\n[database]\npool = -1\n")?;
//!
//! let error = Config::builder()
//!     .env_vars([("APP_PORT", "eighty")])
//!     .file(&path)
//!     .load()
//!     .unwrap_err();
//! # let shown = error.to_string().replace(&path.display().to_string(), "app.toml");
//! assert_eq!(
//!     shown,
//!     "cannot load settings, 3 problems:\n\
//!      \x20 - port: invalid value: string \"eighty\", expected u16 (environment variable APP_PORT)\n\
//!      \x20 - database.url: missing; set it in a config file or with APP_DATABASE__URL\n\
//!      \x20 - database.pool: invalid value: integer `-1`, expected u32 (app.toml, line 4)"
//! );
//!
//! // A file that does not parse is reported with its line, before any value is looked at.
//! std::fs::write(&path, "port = 80\n[database\n")?;
//! let error = Config::builder().no_env().file(&path).load().unwrap_err();
//! # let shown = error.to_string().replace(&path.display().to_string(), "app.toml");
//! assert!(shown.starts_with("cannot load settings: app.toml, line 2: "), "{shown}");
//! # std::fs::remove_dir_all(&dir)?;
//! # }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`Error::problems`] gives the [`Problem`]s one by one, with their keys
//! and [`Origin`]s. It is for programs that report them in their own way.
//!
//! # Testing
//!
//! Tests must not depend on the environment of the machine, and must not
//! change it. The builder takes everything that a test needs instead:
//!
//! - [`Builder::env_vars`] replaces the process environment with a map.
//!   [`Builder::no_env`] replaces it with an empty one.
//! - [`Builder::dotenv_contents`] gives `.env` entries as a string.
//! - [`Builder::provider`] with a [`Value`] adds a layer, as a file would.
//! - [`Builder::no_file`] and [`Builder::no_dotenv`] ignore the files that
//!   the struct names.
//!
//! ```
//! use sokkel_settings::{Origin, Problem, Settings, Source, Value};
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_", config_file = "app.toml", dotenv = ".env")]
//! struct Config {
//!     #[setting(default = 8080)]
//!     port: u16,
//!     database_url: String,
//! }
//!
//! /// The builder every test starts from: nothing from the machine.
//! fn hermetic() -> sokkel_settings::Builder<Config> {
//!     Config::builder().no_env().no_file().no_dotenv()
//! }
//!
//! // A test that the environment overrides a file: a value tree stands in
//! // for the file, placed where the file would be.
//! let origin = Origin::Custom { name: "test file".into() };
//! let mut file = Value::map(origin.clone());
//! file.insert("port", Value::string("9000", origin.clone()));
//! file.insert("database_url", Value::string("postgres://file", origin));
//! let config = hermetic()
//!     .sources([Source::Defaults, Source::provider(file), Source::Env])
//!     .env_vars([("APP_DATABASE_URL", "postgres://env")])
//!     .load()?;
//! assert_eq!(config.port, 9000);
//! assert_eq!(config.database_url, "postgres://env");
//!
//! // A test that a missing setting is reported with its variable.
//! let error = hermetic().load().unwrap_err();
//! assert!(matches!(
//!     &error.problems()[0],
//!     Problem::Missing { key, env } if key == "database_url" && env == &["APP_DATABASE_URL"]
//! ));
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! # Moving from environment-only configuration
//!
//! Some programs read `std::env::var` in many places. Such a program can
//! move to one struct and keep every variable name: give each field the
//! name that it had with `env = "..."`. Later, you can add a prefix and
//! keep the old names as aliases. Then each deployment can change when it
//! is ready.
//!
//! Before:
//!
//! ```no_run
//! let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8080);
//! let database_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");
//! let debug = std::env::var("DEBUG").map(|v| v == "1").unwrap_or(false);
//! # let _ = (port, database_url, debug);
//! ```
//!
//! After step one, the variables are the same. They are now typed,
//! documented, listed and reported together.
//!
//! ```
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! struct Config {
//!     /// The port to listen on.
//!     #[setting(env = "PORT", default = 8080)]
//!     port: u16,
//!     /// Where the database is.
//!     #[setting(env = "DATABASE_URL")]
//!     database_url: String,
//!     /// Log more.
//!     #[setting(env = "DEBUG", default)]
//!     debug: bool,
//! }
//!
//! let config = Config::builder()
//!     .env_vars([("DATABASE_URL", "postgres://db/app"), ("DEBUG", "1")])
//!     .load()?;
//! assert_eq!((config.port, config.debug), (8080, true));
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! Step two adds a prefix for the program's own settings. The old names
//! are still read.
//!
//! ```
//! use sokkel_settings::Settings;
//!
//! #[derive(Debug, serde::Deserialize, Settings)]
//! #[settings(env_prefix = "APP_")]
//! struct Config {
//!     /// The port to listen on.
//!     #[setting(default = 8080, alias = "PORT")]
//!     port: u16,
//!     /// Where the database is; shared with other tools, so no prefix.
//!     #[setting(env = "DATABASE_URL")]
//!     database_url: String,
//!     /// Log more.
//!     #[setting(default, alias = "DEBUG")]
//!     debug: bool,
//! }
//!
//! // An old deployment still works...
//! let old = Config::builder()
//!     .env_vars([("PORT", "9000"), ("DATABASE_URL", "postgres://db/app")])
//!     .load()?;
//! assert_eq!(old.port, 9000);
//! // ...and a new one uses the prefixed names.
//! let new = Config::builder()
//!     .env_vars([("APP_PORT", "9001"), ("DATABASE_URL", "postgres://db/app")])
//!     .load()?;
//! assert_eq!(new.port, 9001);
//! # Ok::<(), sokkel_settings::Error>(())
//! ```
//!
//! # Attributes
//!
//! [`Settings`](derive@Settings) documents the attributes of the derive,
//! each with an example. In short, on the struct:
//!
//! | `#[settings(...)]` | Meaning |
//! |---|---|
//! | `env_prefix = "APP_"` | Prefix of derived variable names; none by default |
//! | `nested_delimiter = "__"` | Joins nested keys in variable names |
//! | `config_env = "APP_CONFIG"` | Variable naming the config file |
//! | `config_file = "app.toml"` | Config file read if present |
//! | `dotenv = ".env"` | `.env` file read if present |
//! | `validate = path` | `fn(&Self) -> Result<(), Violations>`, run after loading |
//!
//! On a field:
//!
//! | `#[setting(...)]` | Meaning |
//! |---|---|
//! | `default` | The type's `Default` |
//! | `default = expr` | This value, of the field's type |
//! | `env = "NAME"` | Variable to read instead of the derived one |
//! | `alias = "NAME"` | One more variable. It can repeat |
//! | `nested` | A struct that derives `Settings` itself |
//! | `secret` | Mask it, when its type is not [`Secret`]. On a `nested` field, mask every setting in it |
//!
//! Serde's `rename`, `rename_all`, `default`, `skip`, `deserialize_with`
//! and `with` are obeyed. `flatten` is refused at compile time.
//!
//! # Features
//!
//! `toml` (the `toml` crate's parser) and `yaml` (`saphyr`) are on by
//! default. Without them, the crate depends on serde alone. A config file
//! in a format that is off is then refused with a message that names the
//! feature.
//!
//! These are not included, and are possible later work:
//!
//! - command-line arguments as a source (use a [`Provider`] meanwhile)
//! - a reload when a file changes
//! - remote sources
//! - JSON
//! - more than one config file
//! - profiles

#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::doc_markdown
)]

extern crate self as sokkel_settings;

mod builder;
mod de;
mod dotenv;
mod error;
mod explain;
mod format;
mod inline;
mod schema;
mod secret;
mod ser;
mod template;
mod validate;
mod value;

pub use builder::{Builder, Provider, Source};
pub use error::{Error, Problem};
pub use explain::{Entry, Explanation, UnknownKey};
pub use format::Format;
pub use schema::{DefaultFn, Field, Schema};
pub use secret::Secret;
pub use ser::SerializeError;
pub use validate::{Violation, Violations};
pub use value::{Map, Origin, Value, ValueKind};

/// Derives [`Settings`](trait@Settings) for a struct with named fields
/// that also derives serde's `Deserialize`.
///
/// The derive reads:
///
/// - the struct's doc comment
/// - the name, type and doc comment of each field
/// - the attributes below
/// - the serde attributes that change names or defaults
///
/// Generic structs, tuple structs and `#[serde(flatten)]` are refused at
/// compile time.
///
/// ```
/// use sokkel_settings::Settings;
///
/// /// Settings for the service.
/// #[derive(Debug, serde::Deserialize, Settings)]
/// struct Config {
///     /// The port to listen on.
///     #[setting(default = 8080)]
///     port: u16,
/// }
///
/// assert_eq!(Config::schema().doc(), "Settings for the service.");
/// assert_eq!(Config::schema().fields()[0].doc(), "The port to listen on.");
/// ```
///
/// # On the struct: `#[settings(...)]`
///
/// You can put options together in one attribute or in several.
///
/// ## `env_prefix = "APP_"`
///
/// The prefix of every derived variable name. There is none by default, so
/// `port` reads `PORT`. [`Builder::env_prefix`] changes it at run time.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "BILLING_")]
/// struct Config {
///     port: u16,
/// }
///
/// let config = Config::builder().env_vars([("BILLING_PORT", "9000")]).load()?;
/// assert_eq!(config.port, 9000);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// ## `nested_delimiter = "__"`
///
/// What joins the parts of a nested key in a variable name. It is `__`
/// unless set, and never empty.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_", nested_delimiter = "__")]
/// struct Config {
///     #[setting(nested)]
///     database: Database,
/// }
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// struct Database {
///     url: String,
/// }
///
/// let config = Config::builder().env_vars([("APP_DATABASE__URL", "postgres://db")]).load()?;
/// assert_eq!(config.database.url, "postgres://db");
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// ## `config_env = "APP_CONFIG"`
///
/// A variable that names the config file. It is read from the environment,
/// or from `.env` if the environment does not set it. When it is set, its
/// file is read instead of `config_file`, and must exist. See
/// [`Builder::config_env`].
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(config_env = "APP_CONFIG")]
/// struct Config {
///     #[setting(default = 8080)]
///     port: u16,
/// }
///
/// assert_eq!(Config::schema().config_env(), Some("APP_CONFIG"));
///
/// // Set to a file that is not there: an error, since it was asked for.
/// let error = Config::builder()
///     .env_vars([("APP_CONFIG", "/nonexistent/staging.toml")])
///     .load()
///     .unwrap_err();
/// assert!(error.to_string().contains("APP_CONFIG"), "{error}");
/// ```
///
/// ## `config_file = "app.toml"`
///
/// A config file that is read when it exists, relative to the working
/// directory. Its extension picks the format. [`Builder::file`] makes a
/// file required, and [`Builder::no_file`] ignores it.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(config_file = "/nonexistent/app.toml")]
/// struct Config {
///     #[setting(default = 8080)]
///     port: u16,
/// }
///
/// // Not there, so the defaults stand.
/// let config = Config::builder().no_env().load()?;
/// assert_eq!(config.port, 8080);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// ## `dotenv = ".env"`
///
/// A `.env` file that is read when it exists, below the config file and
/// the environment. [`Builder::no_dotenv`] ignores it.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_", dotenv = "/nonexistent/.env")]
/// struct Config {
///     #[setting(default = 8080)]
///     port: u16,
/// }
///
/// assert_eq!(Config::schema().dotenv(), Some("/nonexistent/.env"));
/// let config = Config::builder().no_env().load()?;
/// assert_eq!(config.port, 8080);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// ## `validate = path`
///
/// A function `fn(&Self) -> Result<(), Violations>` that runs after the
/// load. Give its path: a free function or an associated one. See
/// [`Violations`].
///
/// ```
/// use sokkel_settings::{Settings, Violations};
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_", validate = Self::check)]
/// struct Config {
///     #[setting(default = 4)]
///     workers: u8,
/// }
///
/// impl Config {
///     fn check(&self) -> Result<(), Violations> {
///         let mut v = Violations::new();
///         v.check(self.workers > 0, "workers", "must be at least 1");
///         v.into_result()
///     }
/// }
///
/// let error = Config::builder().env_vars([("APP_WORKERS", "0")]).load().unwrap_err();
/// assert_eq!(
///     error.to_string(),
///     "cannot load settings: workers: must be at least 1 (environment variable APP_WORKERS)"
/// );
/// ```
///
/// # On a field: `#[setting(...)]`
///
/// ## `default` and `default = expr`
///
/// The value used when no source sets the field. It is the type's
/// `Default`, or an expression of the field's type. The expression can
/// call functions and name `Self`. The type must implement `Serialize`, or
/// be a `Secret` of a type that does.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// struct Config {
///     #[setting(default)]
///     verbose: bool,
///     #[setting(default = 8080)]
///     port: u16,
///     #[setting(default = Self::hosts())]
///     hosts: Vec<String>,
/// }
///
/// impl Config {
///     fn hosts() -> Vec<String> {
///         vec!["a.internal".into()]
///     }
/// }
///
/// let config = Config::builder().no_env().load()?;
/// assert_eq!((config.verbose, config.port), (false, 8080));
/// assert_eq!(config.hosts, ["a.internal"]);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// ## `env = "NAME"`
///
/// The variable to read instead of the derived one. No prefix is added.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     #[setting(env = "DATABASE_URL")]
///     database_url: String,
/// }
///
/// let config = Config::builder().env_vars([("DATABASE_URL", "postgres://db")]).load()?;
/// assert_eq!(config.database_url, "postgres://db");
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// ## `alias = "NAME"`
///
/// One more variable, read when the ones before it are not set. The
/// attribute can repeat. The first name that is set is used.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     #[setting(alias = "PORT", alias = "HTTP_PORT")]
///     port: u16,
/// }
///
/// let config = Config::builder().env_vars([("HTTP_PORT", "8000")]).load()?;
/// assert_eq!(config.port, 8000);
/// let config = Config::builder().env_vars([("HTTP_PORT", "8000"), ("APP_PORT", "9000")]).load()?;
/// assert_eq!(config.port, 9000);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// ## `nested`
///
/// The field is a struct that derives `Settings` itself: a table in a
/// file, and a key prefix in variable names. It takes its defaults and
/// variable names from its own fields. Thus `default`, `env` and `alias`
/// are refused beside it.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     #[setting(nested)]
///     cache: Cache,
/// }
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// struct Cache {
///     #[setting(default = 60)]
///     ttl_seconds: u32,
/// }
///
/// let config = Config::builder().env_vars([("APP_CACHE__TTL_SECONDS", "5")]).load()?;
/// assert_eq!(config.cache.ttl_seconds, 5);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// ## `secret`
///
/// Masks the value in listings and error messages, for a field whose type
/// is not [`Secret`]. On a `nested` field, it masks every setting inside.
/// Fields of type `Secret<T>` or `Option<Secret<T>>` need no attribute.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     #[setting(secret)]
///     pin: u16,
/// }
///
/// let listing = Config::builder().env_vars([("APP_PIN", "1234")]).explain()?;
/// assert_eq!(listing.get("pin").unwrap().value.as_deref(), Some("[redacted]"));
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
///
/// # Serde attributes
///
/// - `rename` and `rename_all` change the key of a setting and its derived
///   variable name.
/// - `default` (on the struct or a field) makes a field optional.
/// - `skip` and `skip_deserializing` leave a field out.
/// - `deserialize_with` and `with` work as in serde.
///
/// ```
/// # use sokkel_settings::Settings;
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[serde(rename_all = "camelCase")]
/// struct Config {
///     #[serde(default)]
///     max_connections: u32,
///     #[serde(rename = "listen")]
///     listen_address: String,
/// }
///
/// let config = Config::builder()
///     .env_vars([("MAXCONNECTIONS", "10"), ("LISTEN", "0.0.0.0:80")])
///     .load()?;
/// assert_eq!((config.max_connections, config.listen_address.as_str()), (10, "0.0.0.0:80"));
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
pub use sokkel_settings_derive::Settings;

use serde::de::DeserializeOwned;

/// A struct of settings. Derive it with
/// [`#[derive(Settings)]`](derive@Settings). Do not implement it by hand.
///
/// ```
/// use sokkel_settings::Settings;
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     #[setting(default = 8080)]
///     port: u16,
/// }
///
/// /// Code that works with any settings struct, such as a `settings` command.
/// fn print_settings<S: Settings>() -> Result<(), sokkel_settings::Error> {
///     print!("{}", S::builder().explain()?);
///     Ok(())
/// }
///
/// print_settings::<Config>()?;
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
pub trait Settings: DeserializeOwned {
    /// The description of the struct that the derive generates: its
    /// fields, docs, defaults and variable names.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// #[settings(env_prefix = "APP_")]
    /// struct Config {
    ///     port: u16,
    /// }
    ///
    /// let schema = Config::schema();
    /// assert_eq!((schema.name(), schema.env_prefix()), ("Config", "APP_"));
    /// ```
    fn schema() -> &'static Schema;

    /// Checks the loaded settings. The derive runs the function named with
    /// `#[settings(validate = path)]` and the validators of nested
    /// structs. [`Builder::load`] calls it after it deserializes.
    ///
    /// ```
    /// use sokkel_settings::{Settings, Violations};
    ///
    /// #[derive(Debug, serde::Deserialize, Settings)]
    /// #[settings(validate = check)]
    /// struct Config {
    ///     workers: u8,
    /// }
    ///
    /// fn check(config: &Config) -> Result<(), Violations> {
    ///     let mut v = Violations::new();
    ///     v.check(config.workers > 0, "workers", "must be at least 1");
    ///     v.into_result()
    /// }
    ///
    /// // Settings built in code can be checked the same way.
    /// assert!(Config { workers: 0 }.validate().is_err());
    /// assert!(Config { workers: 2 }.validate().is_ok());
    /// ```
    fn validate(&self) -> Result<(), Violations> {
        Ok(())
    }

    #[doc(hidden)]
    fn __check(_checker: &mut builder::Checker<'_>, _path: &[&'static str]) {}

    /// A [`Builder`], to choose the sources and then load.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let config = Config::builder()
    ///     .env_vars([("APP_PORT", "9000")])
    ///     .optional_file("app.toml")
    ///     .load()?;
    /// assert_eq!(config.port, 9000);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    fn builder() -> Builder<Self> {
        Builder::new()
    }

    /// Loads from the process environment and the sources that the struct
    /// declares. It is usually the first line of `main`.
    ///
    /// ```no_run
    /// use sokkel_settings::Settings;
    ///
    /// #[derive(Debug, serde::Deserialize, Settings)]
    /// #[settings(env_prefix = "APP_", config_env = "APP_CONFIG", config_file = "app.toml", dotenv = ".env")]
    /// struct Config {
    ///     #[setting(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// fn main() {
    ///     let config = match Config::load() {
    ///         Ok(config) => config,
    ///         Err(error) => {
    ///             eprintln!("{error}");
    ///             std::process::exit(2);
    ///         }
    ///     };
    ///     println!("listening on port {}", config.port);
    /// }
    /// ```
    fn load() -> Result<Self, Error> {
        Self::builder().load()
    }

    /// An example TOML config file, the same as
    /// [`template_for(Format::Toml)`](Self::template_for). It has every
    /// setting with its doc, its variables, and its default or a
    /// placeholder.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// #[settings(env_prefix = "APP_")]
    /// struct Config {
    ///     /// The port to listen on.
    ///     #[setting(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// assert_eq!(
    ///     Config::template(),
    ///     "# The port to listen on.\n# Environment: APP_PORT\n#port = 8080\n"
    /// );
    /// ```
    fn template() -> String {
        template::file(Self::schema(), Format::Toml)
    }

    /// An example config file in TOML or YAML. It is written from the
    /// struct's docs and defaults, so it always agrees with the code.
    ///
    /// Every setting is there, with its doc comment and the variables that
    /// set it (aliases included). Settings are commented out with a bare
    /// `#`, explanations with `# `:
    ///
    /// - A setting with a default shows it. Thus the file loads as the
    ///   defaults do. If you remove the `#`, nothing changes until you
    ///   edit the value.
    /// - A setting without a default shows a placeholder, marked
    ///   `Required.` or `Optional.`.
    /// - A secret shows a placeholder, never its value or its default.
    /// - Nested structs are TOML tables or YAML nested maps. If the field
    ///   of a nested struct has a serde default, the whole struct is
    ///   commented out, header included. The reason is that an empty table
    ///   would stop that default.
    ///
    /// You need no cargo feature to write YAML, but you need one to read
    /// it back. [`env_template`](Self::env_template) writes the same as a
    /// `.env` file.
    ///
    /// ```
    /// use sokkel_settings::{Format, Secret, Settings};
    ///
    /// /// Settings for the billing service.
    /// #[derive(serde::Deserialize, Settings)]
    /// #[settings(env_prefix = "APP_")]
    /// struct Config {
    ///     /// The port to listen on.
    ///     #[setting(default = 8080)]
    ///     port: u16,
    ///     /// The key for the payments API.
    ///     api_key: Secret<String>,
    ///     /// The database.
    ///     #[setting(nested)]
    ///     database: Database,
    /// }
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// struct Database {
    ///     /// Where the database is.
    ///     #[setting(alias = "DATABASE_URL")]
    ///     url: String,
    ///     /// How many connections to keep.
    ///     #[setting(default = 5)]
    ///     pool: u32,
    /// }
    ///
    /// assert_eq!(
    ///     Config::template_for(Format::Yaml),
    ///     r#"# Settings for the billing service.
    ///
    /// ## The port to listen on.
    /// ## Environment: APP_PORT
    /// #port: 8080
    ///
    /// ## The key for the payments API.
    /// ## Environment: APP_API_KEY
    /// ## Secret: better set through the environment or a secrets directory.
    /// #api_key: ""
    ///
    /// ## The database.
    /// database:
    ///   ## Where the database is.
    ///   ## Environment: APP_DATABASE__URL, DATABASE_URL
    ///   ## Required.
    ///   #url: ""
    ///
    ///   ## How many connections to keep.
    ///   ## Environment: APP_DATABASE__POOL
    ///   #pool: 5
    /// "#
    /// );
    ///
    /// // The TOML file says the same.
    /// assert!(Config::template_for(Format::Toml).contains("[database]\n\n# Where the database is."));
    /// ```
    fn template_for(format: Format) -> String {
        template::file(Self::schema(), format)
    }

    /// An example `.env` file: every variable that the settings read,
    /// commented out, with the doc of its setting. The names are the ones
    /// that the environment source reads, prefix and nested delimiter
    /// included. The other names of a setting are listed as `Also read`.
    ///
    /// Defaults and placeholders follow the same rules as in
    /// [`template_for`](Self::template_for). The variables of a nested
    /// struct are grouped under its key.
    ///
    /// A default is written as the text of the variable. Like any
    /// variable, it reads back only into a type that says what it expects,
    /// not into an `#[serde(untagged)]` enum (see [Environment
    /// variables](crate#environment-variables)).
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
    ///     /// The database.
    ///     #[setting(nested)]
    ///     database: Database,
    /// }
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// struct Database {
    ///     /// Where the database is.
    ///     #[setting(alias = "DATABASE_URL")]
    ///     url: String,
    ///     /// The hosts to try, in order.
    ///     #[setting(default = vec!["a.internal".to_owned(), "b.internal".to_owned()])]
    ///     hosts: Vec<String>,
    /// }
    ///
    /// assert_eq!(
    ///     Config::env_template(),
    ///     r#"# The port to listen on.
    /// #APP_PORT=8080
    ///
    /// ## The key for the payments API.
    /// ## Secret: better set through the environment or a secrets directory.
    /// #APP_API_KEY=
    ///
    /// ## The database.
    /// ## [database]
    ///
    /// ## Where the database is.
    /// ## Also read: DATABASE_URL
    /// ## Required.
    /// #APP_DATABASE__URL=
    ///
    /// ## The hosts to try, in order.
    /// #APP_DATABASE__HOSTS='["a.internal", "b.internal"]'
    /// "#
    /// );
    /// ```
    fn env_template() -> String {
        template::env(Self::schema())
    }
}

/// The README's examples, compiled and run as doc tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

/// What the derive's generated code uses. Not part of the API.
///
/// The derive refuses what it cannot support:
///
/// ```compile_fail
/// #[derive(serde::Deserialize, sokkel_settings::Settings)]
/// struct Generic<T> { value: T }
/// ```
///
/// ```compile_fail
/// #[derive(serde::Deserialize, sokkel_settings::Settings)]
/// struct Tuple(u16);
/// ```
///
/// ```compile_fail
/// #[derive(serde::Deserialize, sokkel_settings::Settings)]
/// struct Flat {
///     #[serde(flatten)]
///     rest: std::collections::HashMap<String, String>,
/// }
/// ```
///
/// ```compile_fail
/// #[derive(serde::Deserialize, sokkel_settings::Settings)]
/// struct Unknown {
///     #[setting(defualt = 1)]
///     port: u16,
/// }
/// ```
///
/// ```compile_fail
/// // A default must have the field's type.
/// #[derive(serde::Deserialize, sokkel_settings::Settings)]
/// struct Mistyped {
///     #[setting(default = "8080")]
///     port: u16,
/// }
/// ```
///
/// ```compile_fail
/// // A nested struct must derive Settings itself.
/// #[derive(serde::Deserialize)]
/// struct Plain { url: String }
/// #[derive(serde::Deserialize, sokkel_settings::Settings)]
/// struct Outer {
///     #[setting(nested)]
///     plain: Plain,
/// }
/// ```
#[doc(hidden)]
pub mod __private {
    pub use crate::builder::Checker;
    use crate::{Origin, Secret, SerializeError, Value};

    /// Turns a default into a value tree, seeing through [`Secret`].
    pub trait ToValue {
        fn to_value(&self) -> Result<Value, SerializeError>;
    }

    impl<T: serde::Serialize + ?Sized> ToValue for T {
        fn to_value(&self) -> Result<Value, SerializeError> {
            Value::from_serialize(self, &Origin::Default)
        }
    }

    impl<T: serde::Serialize> ToValue for Secret<T> {
        fn to_value(&self) -> Result<Value, SerializeError> {
            Value::from_serialize(self.expose(), &Origin::Default)
        }
    }

    /// Tells by type, not by spelling, whether a field is a [`Secret`]:
    /// `(&&SecretProbe::<T>::new()).is_secret()` picks [`SecretByType`]
    /// for `Secret<_>` and `Option<Secret<_>>`, aliases included, and
    /// [`NotSecretByType`] for anything else.
    pub struct SecretProbe<T: ?Sized>(core::marker::PhantomData<T>);

    impl<T: ?Sized> SecretProbe<T> {
        /// A probe for `T`.
        #[must_use]
        pub const fn new() -> Self {
            Self(core::marker::PhantomData)
        }
    }

    impl<T: ?Sized> Default for SecretProbe<T> {
        fn default() -> Self {
            Self::new()
        }
    }

    /// The answer for secret types.
    pub trait SecretByType {
        /// True.
        fn is_secret(&self) -> bool {
            true
        }
    }

    impl<T> SecretByType for &SecretProbe<Secret<T>> {}
    impl<T> SecretByType for &SecretProbe<Option<Secret<T>>> {}

    /// The answer for every other type.
    pub trait NotSecretByType {
        /// False.
        fn is_secret(&self) -> bool {
            false
        }
    }

    impl<T: ?Sized> NotSecretByType for SecretProbe<T> {}
}
