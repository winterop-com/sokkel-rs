//! The settings listing and the example file.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::TempDir;
use serde::Deserialize;
use sokkel_settings::{Origin, Secret, Settings};

/// The service's settings.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    /// The port to listen on.
    #[setting(default = 8080)]
    port: u16,
    /// Hosts allowed to call.
    #[setting(default = vec!["localhost".to_owned()])]
    hosts: Vec<String>,
    /// A name to show.
    label: Option<String>,
    /// The database.
    #[setting(nested)]
    database: Database,
}

/// Where data lives.
#[derive(Debug, Deserialize, Settings)]
struct Database {
    /// The connection string.
    #[setting(env = "DATABASE_URL", alias = "PG_URL")]
    url: String,
    /// The password.
    password: Secret<String>,
    /// How many connections to keep.
    #[setting(default = 5)]
    pool: u32,
}

#[test]
fn explain_lists_values_sources_and_docs() {
    let dir = TempDir::new();
    let file = dir.write(
        "app.toml",
        "hosts = [\"a\", \"b\"]\nhots = 1\n\n[database]\npool = 9\nspare = true\n",
    );
    let explanation = Config::builder()
        .env_vars([("APP_DATABASE__PASSWORD", "hunter2"), ("APP_PORT", "9090")])
        .file(&file)
        .explain()
        .unwrap();

    let port = explanation.get("port").unwrap();
    assert_eq!(port.value.as_deref(), Some("9090"));
    assert_eq!(
        port.origin,
        Some(Origin::Env {
            var: "APP_PORT".into()
        })
    );
    assert_eq!(port.doc, "The port to listen on.");
    assert_eq!(port.ty, "u16");

    let password = explanation.get("database.password").unwrap();
    assert_eq!(password.value.as_deref(), Some("[redacted]"));
    assert!(password.secret);

    let url = explanation.get("database.url").unwrap();
    assert_eq!(url.value, None);
    assert_eq!(url.env, ["DATABASE_URL", "PG_URL"]);

    let unknown: Vec<&str> = explanation
        .unknown()
        .iter()
        .map(|u| u.key.as_str())
        .collect();
    assert_eq!(unknown, ["database.spare", "hots"]);

    let text = explanation.to_string();
    assert!(!text.contains("hunter2"), "{text}");
    let path = file.display();
    let expected = format!(
        "port = 9090
  from environment variable APP_PORT
  env APP_PORT
  The port to listen on.

hosts = [\"a\", \"b\"]
  from {path}, line 1
  env APP_HOSTS
  Hosts allowed to call.

label is not set
  env APP_LABEL
  A name to show.

database.url is not set
  env DATABASE_URL, PG_URL
  The connection string.

database.password = [redacted]
  from environment variable APP_DATABASE__PASSWORD
  env APP_DATABASE__PASSWORD
  The password.

database.pool = 9
  from {path}, line 5
  env APP_DATABASE__POOL
  How many connections to keep.

Keys no setting reads:
  database.spare ({path}, line 6)
  hots ({path}, line 2)
"
    );
    assert_eq!(text, expected);
}

#[test]
fn explain_works_when_values_are_bad() {
    let explanation = Config::builder()
        .env_vars([("APP_PORT", "not a number")])
        .explain()
        .unwrap();
    assert_eq!(
        explanation.get("port").unwrap().value.as_deref(),
        Some("not a number")
    );
}

const TEMPLATE: &str = r#"# The service's settings.

# The port to listen on.
# Environment: APP_PORT
#port = 8080

# Hosts allowed to call.
# Environment: APP_HOSTS
#hosts = ["localhost"]

# A name to show.
# Environment: APP_LABEL
# Optional.
#label = ""

# The database.
[database]

# The connection string.
# Environment: DATABASE_URL, PG_URL
# Required.
#url = ""

# The password.
# Environment: APP_DATABASE__PASSWORD
# Secret: better set through the environment or a secrets directory.
#password = ""

# How many connections to keep.
# Environment: APP_DATABASE__POOL
#pool = 5
"#;

#[test]
fn the_template_documents_every_setting() {
    assert_eq!(Config::template(), TEMPLATE);
}

#[test]
fn the_template_loads_as_the_defaults() {
    let dir = TempDir::new();
    let file = dir.write("app.toml", &Config::template());
    let config = Config::builder()
        .env_vars([
            ("DATABASE_URL", "postgres://x"),
            ("APP_DATABASE__PASSWORD", "p"),
        ])
        .file(file)
        .load()
        .unwrap();
    assert_eq!(config.port, 8080);
    assert_eq!(config.hosts, ["localhost"]);
    assert_eq!(config.database.pool, 5);
    assert_eq!(config.label, None);
}

#[test]
fn a_default_toml_cannot_write_is_commented_out() {
    #[derive(Debug, Deserialize, Settings)]
    struct Holes {
        #[setting(default = vec![None, Some(1)])]
        items: Vec<Option<u8>>,
    }
    let template = Holes::template();
    assert!(
        template.contains(
            "# Its default, [null, 1], holds a null, which TOML cannot write.\n#items = []\n"
        ),
        "{template}"
    );
    let dir = TempDir::new();
    let file = dir.write("holes.toml", &template);
    let holes = Holes::builder()
        .env_vars(NONE_VARS)
        .file(file)
        .load()
        .unwrap();
    assert_eq!(holes.items, [None, Some(1)]);
}

const NONE_VARS: [(&str, &str); 0] = [];
