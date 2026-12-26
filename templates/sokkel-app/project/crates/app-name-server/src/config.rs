//! The server's settings: one typed [`Settings`] struct, read once at
//! start-up and handed to what needs it.
//!
//! Values come from these sources, lowest precedence first; each overrides
//! the ones above it:
//!
//! 1. the defaults written here;
//! 2. a `.env` file in the working directory;
//! 3. the config file: `app-name.toml`, or `app-name.yaml`, in the working
//!    directory (both at once is refused, as one of them would be silently
//!    ignored), or the file `APP_NAME_CONFIG` names, which must exist;
//! 4. the secrets directory, one file per setting named like its variable:
//!    `APP_NAME_SECRETS_DIR`, or `/run/secrets` where Docker and Kubernetes
//!    mount them;
//! 5. environment variables;
//! 6. the command line's flags ([`Flags`]).
//!
//! Every setting has a variable derived from its key (`server.listen` is
//! `APP_NAME_SERVER__LISTEN`); `DATABASE_URL` is read too, as an alias. The
//! standard `OTEL_*` variables are not settings: the OpenTelemetry SDK
//! reads them itself.
//!
//! `app-name config explain` lists every setting with its value and where it
//! came from; `app-name config template` writes an example file. The example
//! files at the repository's root are generated from this struct, and a
//! test fails when they fall behind.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use sokkel_settings::{
    Builder, Format, Origin, Secret, Settings as _, Source, Value, Violations,
};
use sqlx::postgres::PgConnectOptions;

use crate::telemetry::{EXPORT_FILTER, LOG_FILTER};

/// The config file read when `APP_NAME_CONFIG` does not name one.
pub const TOML_FILE: &str = "app-name.toml";
/// The config file read instead of `app-name.toml`, when only it is there.
pub const YAML_FILE: &str = "app-name.yaml";
/// The variable naming the config file to read.
pub const CONFIG_VAR: &str = "APP_NAME_CONFIG";
/// The variable naming the secrets directory.
pub const SECRETS_VAR: &str = "APP_NAME_SECRETS_DIR";
/// The secrets directory when `APP_NAME_SECRETS_DIR` does not name one.
pub const SECRETS_DIR: &str = "/run/secrets";

/// Settings for the App Name server.
#[derive(Debug, Deserialize, sokkel_settings::Settings)]
#[settings(env_prefix = "APP_NAME_", config_env = "APP_NAME_CONFIG", validate = Settings::check)]
pub struct Settings {
    /// The HTTP server.
    #[setting(nested)]
    pub server: Server,
    /// The Postgres database.
    #[setting(nested)]
    pub database: Database,
    /// The log on standard error, and what goes out over OTLP. Where it
    /// goes is OpenTelemetry's own `OTEL_*` variables: see
    /// docs/development.md.
    #[setting(nested)]
    pub telemetry: Telemetry,
}

/// The HTTP server.
#[derive(Debug, Deserialize, sokkel_settings::Settings)]
pub struct Server {
    /// Where the server listens: an address and a port.
    #[setting(default = String::from("127.0.0.1:8080"))]
    pub listen: String,
    /// Whether the session cookie is always Secure, which a browser keeps
    /// only over HTTPS. Off, it is Secure when the request came over HTTPS
    /// (an https Origin, or X-Forwarded-Proto from a proxy in front), so
    /// plain HTTP by IP address works in development.
    #[setting(default)]
    pub secure_cookies: bool,
    /// The only host names the server answers, such as localhost or
    /// app.example.org; any other Host is refused (421), against DNS
    /// rebinding. A name without a port allows any port. Empty, the
    /// default, answers any.
    #[setting(default)]
    pub allowed_hosts: Vec<String>,
    /// Whether the server serves the API reference at /api/docs. The page
    /// loads its script from a public CDN, at no fixed version. The
    /// script can make requests as the person who opens the page. Off,
    /// the default, the address answers 404. Turn it on for development
    /// only, as make server and make demo do.
    #[setting(default)]
    pub api_reference: bool,
    /// How many seconds the open requests get to end after SIGTERM or
    /// Ctrl-C. After this time the server stops, and cuts the
    /// connections that are still open. The default is below the 30
    /// seconds that a container usually gets.
    #[setting(default = 25)]
    pub stop_seconds: u64,
}

/// The Postgres database.
#[derive(Debug, Deserialize, sokkel_settings::Settings)]
pub struct Database {
    /// The database's URL, such as postgres://app_name@127.0.0.1:54330/app_name.
    /// It may hold the password, so it is kept secret.
    #[setting(alias = "DATABASE_URL")]
    pub url: Secret<String>,
    /// The password, when it is kept apart from the URL (in the secrets
    /// directory, say); it replaces any password the URL holds.
    pub password: Option<Secret<String>>,
    /// The most connections the server keeps open.
    #[setting(default = 10)]
    pub max_connections: u32,
}

/// The log on standard error, and what goes out over OTLP.
#[derive(Debug, Deserialize, sokkel_settings::Settings)]
pub struct Telemetry {
    /// The deployment, as deployment.environment.name on everything
    /// exported, such as production or demo.
    pub environment: Option<String>,
    /// What the log on standard error shows, in RUST_LOG's syntax.
    #[setting(default = LOG_FILTER.to_owned(), alias = "RUST_LOG")]
    pub log_filter: String,
    /// Which spans and log events go out over OTLP, in RUST_LOG's syntax.
    #[setting(default = EXPORT_FILTER.to_owned())]
    pub export_filter: String,
}

impl Settings {
    fn check(&self) -> Result<(), Violations> {
        let mut v = Violations::new();
        v.check(
            !self.server.listen.trim().is_empty(),
            "server.listen",
            "must be an address and a port, such as 127.0.0.1:8080",
        );
        v.check(
            self.database.max_connections > 0,
            "database.max_connections",
            "must be at least 1",
        );
        v.into_result()
    }
}

impl Database {
    /// How to connect: the URL, with the password set apart in its place.
    /// The error does not repeat the URL, which may hold a password.
    pub fn connect_options(&self) -> anyhow::Result<PgConnectOptions> {
        let mut options: PgConnectOptions = self
            .url
            .expose()
            .trim()
            .parse()
            .map_err(|e| anyhow::anyhow!("database.url is not a Postgres URL: {e}"))?;
        if let Some(password) = &self.password {
            options = options.password(password.expose());
        }
        Ok(options)
    }
}

/// Both config files are there, and no `APP_NAME_CONFIG` says which to read.
#[derive(Debug, thiserror::Error)]
#[error(
    "both {toml} and {yaml} are there: keep one, or name the one to read with APP_NAME_CONFIG",
    toml = .toml.display(),
    yaml = .yaml.display()
)]
pub struct TwoConfigFiles {
    /// The TOML file.
    pub toml: PathBuf,
    /// The YAML file.
    pub yaml: PathBuf,
}

/// Where the settings are read from.
#[derive(Clone, Debug)]
pub struct Sources {
    /// The config file read, if it is there: `APP_NAME_CONFIG`'s, or
    /// `app-name.toml` or `app-name.yaml` in the working directory.
    pub file: PathBuf,
    /// Whether `APP_NAME_CONFIG` named the file.
    pub named: bool,
    /// The `.env` file read, if it is there.
    pub dotenv: PathBuf,
    /// The secrets directory read, if it is there.
    pub secrets_dir: PathBuf,
}

/// Where to read the settings from: read first, from `.env` and the
/// environment only, the same way the settings read them.
#[derive(Debug, Deserialize, sokkel_settings::Settings)]
struct Bootstrap {
    #[setting(env = "APP_NAME_CONFIG")]
    config: Option<String>,
    #[setting(env = "APP_NAME_SECRETS_DIR")]
    secrets_dir: Option<String>,
}

/// The builder the server loads its settings with, reading from the
/// working directory and the process environment.
pub fn builder() -> anyhow::Result<(Builder<Settings>, Sources)> {
    builder_in(Path::new("."), None)
}

/// The builder for the working directory `dir` and the environment `env`
/// (the process's when `None`): what tests use to stay off the machine's
/// own files and variables.
pub fn builder_in(
    dir: &Path,
    env: Option<Vec<(String, String)>>,
) -> anyhow::Result<(Builder<Settings>, Sources)> {
    let at = |name: &str| {
        if dir == Path::new(".") {
            PathBuf::from(name)
        } else {
            dir.join(name)
        }
    };
    let dotenv = at(".env");
    let mut bootstrap = Bootstrap::builder()
        .sources([Source::DotEnv, Source::Env])
        .dotenv(dotenv.clone());
    if let Some(vars) = &env {
        bootstrap = bootstrap.env_vars(vars.clone());
    }
    let bootstrap = bootstrap.load()?;
    let given = |value: Option<String>| value.filter(|v| !v.trim().is_empty());
    let (toml, yaml) = (at(TOML_FILE), at(YAML_FILE));
    let named = given(bootstrap.config).map(|p| PathBuf::from(p.trim()));
    if named.is_none() && toml.is_file() && yaml.is_file() {
        return Err(TwoConfigFiles { toml, yaml }.into());
    }
    let file = match &named {
        Some(path) => path.clone(),
        None if !toml.is_file() && yaml.is_file() => yaml,
        None => toml,
    };
    let sources = Sources {
        named: named.is_some(),
        file: file.clone(),
        dotenv,
        secrets_dir: given(bootstrap.secrets_dir)
            .map_or_else(|| PathBuf::from(SECRETS_DIR), PathBuf::from),
    };
    let mut builder = Settings::builder()
        .dotenv(sources.dotenv.clone())
        .optional_file(file)
        .secrets_dir(sources.secrets_dir.clone());
    if let Some(vars) = env {
        builder = builder.env_vars(vars);
    }
    Ok((builder, sources))
}

/// Values given on the command line. They win over every other source,
/// and stand in for a bad value below them rather than fail on it.
#[derive(Clone, Debug, Default)]
pub struct Flags {
    /// `--addr`: `server.listen`.
    pub listen: Option<String>,
}

impl Flags {
    /// `builder` with the flags on top of every other source, each value
    /// naming its flag as where it came from.
    pub fn apply(&self, builder: Builder<Settings>) -> Builder<Settings> {
        let from = |flag: &str| Origin::Custom { name: flag.into() };
        let Some(listen) = &self.listen else {
            return builder;
        };
        let mut flags = Value::map(from("the command line"));
        flags.insert("server.listen", Value::string(listen, from("--addr")));
        builder.provider(flags)
    }
}

/// Load the settings from the working directory and the environment, with
/// `flags` on top.
pub fn load(flags: &Flags) -> anyhow::Result<Settings> {
    let (builder, _) = builder()?;
    Ok(flags.apply(builder).load()?)
}

/// What `app-name config explain` prints: where the settings were read from,
/// then each setting with its value (a secret's redacted) and its source.
pub fn explain(builder: &Builder<Settings>, sources: &Sources) -> anyhow::Result<String> {
    let there = |path: &Path| if path.exists() { "" } else { " (not there)" };
    let file = if sources.named {
        format!("{} (named by {CONFIG_VAR})", sources.file.display())
    } else if sources.file.is_file() {
        sources.file.display().to_string()
    } else {
        format!("none ({TOML_FILE} or {YAML_FILE} here, or {CONFIG_VAR})")
    };
    Ok(format!(
        "Config file: {file}\n.env file: {}{}\nSecrets directory: {}{}\n\n{}",
        sources.dotenv.display(),
        there(&sources.dotenv),
        sources.secrets_dir.display(),
        there(&sources.secrets_dir),
        builder.explain()?
    ))
}

/// An example settings file: every setting with its doc, its variables
/// and its default.
pub fn template(format: TemplateFormat) -> String {
    match format {
        TemplateFormat::Toml => Settings::template(),
        TemplateFormat::Yaml => Settings::template_for(Format::Yaml),
        TemplateFormat::Env => Settings::env_template(),
    }
}

/// The formats `app-name config template` writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum TemplateFormat {
    /// An `app-name.toml`.
    Toml,
    /// An `app-name.yaml`.
    Yaml,
    /// A `.env` file.
    Env,
}
