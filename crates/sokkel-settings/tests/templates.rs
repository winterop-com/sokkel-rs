//! The example files round-trip: loading a generated TOML, YAML or `.env`
//! file gives the settings the defaults give, before and after its
//! commented-out settings are uncommented, and the `.env` file names
//! exactly the variables the environment source reads.
//!
//! Each format's loads need its cargo feature; the rest runs without any.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sokkel_settings::{Builder, Secret, Settings};

#[derive(Debug, PartialEq, Deserialize, Serialize)]
enum Level {
    Info,
    Custom(u8),
}

/// Every kind of setting a template has to write.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    /// The port to listen on.
    #[setting(default = 8080, alias = "PORT")]
    port: u16,
    /// A string that needs escaping in every format.
    #[setting(default = String::from("it's \"quoted\"\nand $HOME # not a comment"))]
    motto: String,
    /// An empty string.
    #[setting(default = String::new())]
    empty: String,
    #[setting(default)]
    verbose: bool,
    #[setting(default = 0.25)]
    ratio: f64,
    #[setting(default = vec!["en".to_owned(), "nb".to_owned()])]
    languages: Vec<String>,
    /// Keys YAML would read as numbers if they were not quoted.
    #[setting(default = BTreeMap::from([
        ("a b".to_owned(), 1),
        ("c".to_owned(), 2),
        ("0xFF".to_owned(), 3),
        ("0o10".to_owned(), 4),
        ("1e3".to_owned(), 5),
    ]))]
    weights: BTreeMap<String, u8>,
    #[setting(default = Level::Custom(3))]
    level: Level,
    /// A key YAML would read as a boolean if it were not quoted.
    #[serde(rename = "yes")]
    #[setting(default = true)]
    confirmed: bool,
    /// A default TOML and variables cannot write.
    #[setting(default = Some(vec![Some(1), None]))]
    holes: Option<Vec<Option<u8>>>,
    /// Where the database is: required.
    #[setting(env = "DATABASE_URL")]
    database_url: String,
    /// Optional, with no default.
    log_file: Option<String>,
    /// A required secret.
    api_key: Secret<String>,
    /// A secret with a default, which no template may show.
    #[setting(default = Secret::new("dev-token".to_owned()))]
    token: Secret<String>,
    /// The database.
    #[setting(nested)]
    database: Database,
    /// The cache; without settings of its own, a fallback struct.
    #[setting(nested)]
    #[serde(default = "fallback_cache")]
    cache: Cache,
}

#[derive(Debug, Deserialize, Settings)]
struct Database {
    /// The host.
    host: String,
    #[setting(default = 5)]
    pool: u32,
    /// TLS to the database.
    #[setting(nested)]
    tls: Tls,
}

#[derive(Debug, Deserialize, Settings)]
struct Tls {
    #[setting(default)]
    enabled: bool,
    cert: Option<String>,
}

#[derive(Debug, Deserialize, Settings)]
struct Cache {
    #[setting(default = 60)]
    ttl: u32,
    backend: String,
}

fn fallback_cache() -> Cache {
    Cache {
        ttl: 600,
        backend: "memory".into(),
    }
}

/// Everything a loaded config holds, secrets included, to compare loads.
fn fingerprint(config: &Config) -> String {
    format!(
        "{config:?} api_key={} token={}",
        config.api_key.expose(),
        config.token.expose()
    )
}

/// The required settings outside the cache, which keep its serde default
/// in force.
const REQUIRED: [(&str, &str); 3] = [
    ("DATABASE_URL", "postgres://db/app"),
    ("APP_API_KEY", "pk_123"),
    ("APP_DATABASE__HOST", "db.internal"),
];

/// Every setting with no default, and the secret with one: what the
/// placeholders would set once uncommented.
const NO_DEFAULT: [(&str, &str); 7] = [
    ("DATABASE_URL", "postgres://db/app"),
    ("APP_API_KEY", "pk_123"),
    ("APP_DATABASE__HOST", "db.internal"),
    ("APP_LOG_FILE", "/var/log/app.log"),
    ("APP_DATABASE__TLS__CERT", "cert.pem"),
    ("APP_CACHE__BACKEND", "redis"),
    ("APP_TOKEN", "t0k3n"),
];

/// Takes the `#` off every commented-out setting, as a reader would: a `#`
/// followed directly by text. Explanations (`# text`) stay.
fn uncomment(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        let (lead, rest) = line.split_at(indent);
        match rest.strip_prefix('#') {
            Some(after) if !after.is_empty() && !after.starts_with([' ', '#']) => {
                out.push_str(lead);
                out.push_str(after);
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// The builder the comparisons use: no machine environment, no files.
fn hermetic(vars: &[(&str, &str)]) -> Builder<Config> {
    Config::builder()
        .no_dotenv()
        .no_file()
        .env_vars(vars.iter().copied())
}

fn baseline(vars: &[(&str, &str)]) -> String {
    fingerprint(&hermetic(vars).load().unwrap())
}

#[test]
fn secrets_never_appear_in_a_template() {
    for text in [
        Config::template_for(sokkel_settings::Format::Toml),
        Config::template_for(sokkel_settings::Format::Yaml),
        Config::env_template(),
    ] {
        assert!(!text.contains("dev-token"), "{text}");
        assert!(text.contains("Secret: better set"), "{text}");
    }
}

mod dotted {
    use sokkel_settings::{Secret, Settings};

    /// A key with a dot in it, and a nested setting with the same dotted
    /// path: the secret must stay secret.
    #[derive(serde::Deserialize, Settings)]
    pub struct Config {
        #[serde(rename = "a.b")]
        #[setting(default = Secret::new("hidden-default".to_owned()))]
        pub hidden: Secret<String>,
        #[setting(nested)]
        pub a: Inner,
    }

    #[derive(serde::Deserialize, Settings)]
    pub struct Inner {
        #[setting(default = String::from("shown"))]
        pub b: String,
    }
}

#[test]
fn a_dotted_key_does_not_take_a_nested_settings_place() {
    for text in [
        dotted::Config::template(),
        dotted::Config::template_for(sokkel_settings::Format::Yaml),
        dotted::Config::env_template(),
    ] {
        assert!(!text.contains("hidden-default"), "{text}");
        assert!(text.contains("shown"), "{text}");
    }
}

#[test]
fn the_toml_template_is_the_default_one() {
    assert_eq!(
        Config::template(),
        Config::template_for(sokkel_settings::Format::Toml)
    );
}

#[test]
fn every_template_marks_required_and_optional_settings() {
    for text in [
        Config::template(),
        Config::template_for(sokkel_settings::Format::Yaml),
        Config::env_template(),
    ] {
        // database_url, database.host, cache.backend.
        assert_eq!(text.matches("# Required.\n").count(), 3, "{text}");
        // log_file, database.tls.cert.
        assert_eq!(text.matches("# Optional.\n").count(), 2, "{text}");
        assert_eq!(text.matches("its default applies.").count(), 1, "{text}");
    }
}

#[test]
fn the_env_template_names_exactly_the_variables_read() {
    let template = Config::env_template();
    let explanation = Config::builder()
        .no_env()
        .no_dotenv()
        .no_file()
        .explain()
        .unwrap();

    // Each setting's first name is an assignment; the others are listed.
    let mut assigned = Vec::new();
    let mut also = BTreeMap::new();
    let mut pending: Option<Vec<String>> = None;
    for line in template.lines() {
        if let Some(names) = line.strip_prefix("# Also read: ") {
            pending = Some(names.split(", ").map(str::to_owned).collect());
        } else if let Some((name, _)) = line
            .strip_prefix('#')
            .filter(|l| !l.starts_with(' '))
            .and_then(|l| l.split_once('='))
        {
            assigned.push(name.to_owned());
            also.insert(name.to_owned(), pending.take().unwrap_or_default());
        }
    }

    let expected: Vec<String> = explanation
        .entries()
        .iter()
        .map(|e| e.env[0].clone())
        .collect();
    assert_eq!(assigned, expected);
    for entry in explanation.entries() {
        assert_eq!(also[&entry.env[0]], entry.env[1..], "{}", entry.key);
    }
}

#[test]
fn the_env_template_loads_as_the_defaults_do() {
    let template = Config::env_template();
    let as_written = hermetic(&REQUIRED)
        .dotenv_contents(template.clone())
        .load()
        .unwrap();
    assert_eq!(fingerprint(&as_written), baseline(&REQUIRED));

    // Uncommented, every default it shows comes back the same. A variable
    // cannot write the default with a null, so its placeholder is set from
    // the environment, as the other placeholders are.
    let vars = [NO_DEFAULT.as_slice(), &[("APP_HOLES", "[1, 2]")]].concat();
    let uncommented = hermetic(&vars)
        .dotenv_contents(uncomment(&template))
        .load()
        .unwrap();
    assert_eq!(fingerprint(&uncommented), baseline(&vars));
}

#[cfg(feature = "toml")]
#[test]
fn the_toml_template_round_trips() {
    let dir = common::TempDir::new();
    let template = Config::template();

    let file = dir.write("app.toml", &template);
    let as_written = hermetic(&REQUIRED).file(&file).load().unwrap();
    assert_eq!(fingerprint(&as_written), baseline(&REQUIRED));

    // TOML cannot write the default with a null either.
    let vars = [NO_DEFAULT.as_slice(), &[("APP_HOLES", "[1, 2]")]].concat();
    let file = dir.write("uncommented.toml", &uncomment(&template));
    let uncommented = hermetic(&vars).file(&file).load().unwrap();
    assert_eq!(fingerprint(&uncommented), baseline(&vars));
}

#[cfg(feature = "yaml")]
#[test]
fn the_yaml_template_round_trips() {
    let dir = common::TempDir::new();
    let template = Config::template_for(sokkel_settings::Format::Yaml);

    let file = dir.write("app.yaml", &template);
    let as_written = hermetic(&REQUIRED).file(&file).load().unwrap();
    assert_eq!(fingerprint(&as_written), baseline(&REQUIRED));

    // YAML can write the default with a null, so nothing stands in for it.
    let file = dir.write("uncommented.yaml", &uncomment(&template));
    let uncommented = hermetic(&NO_DEFAULT).file(&file).load().unwrap();
    assert_eq!(fingerprint(&uncommented), baseline(&NO_DEFAULT));
}

#[cfg(all(feature = "toml", feature = "yaml"))]
#[test]
fn toml_and_yaml_templates_give_the_same_settings() {
    let dir = common::TempDir::new();
    let toml = dir.write("app.toml", &uncomment(&Config::template()));
    let yaml = dir.write(
        "app.yaml",
        &uncomment(&Config::template_for(sokkel_settings::Format::Yaml)),
    );
    let vars = [NO_DEFAULT.as_slice(), &[("APP_HOLES", "[1, 2]")]].concat();
    let from_toml = hermetic(&vars).file(&toml).load().unwrap();
    let from_yaml = hermetic(&vars).file(&yaml).load().unwrap();
    assert_eq!(fingerprint(&from_toml), fingerprint(&from_yaml));
}
