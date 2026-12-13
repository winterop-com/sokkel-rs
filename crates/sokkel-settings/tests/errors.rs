//! Errors: every problem at once, each naming its key and source; the
//! validator; and secrets kept out of messages.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::TempDir;
use serde::Deserialize;
use sokkel_settings::{Origin, Problem, Secret, Settings, Violations};

const NONE: [(&str, &str); 0] = [];

#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_", validate = check)]
struct Config {
    #[setting(default = 8080)]
    port: u16,
    workers: u8,
    #[setting(nested)]
    database: Database,
}

#[derive(Debug, Deserialize, Settings)]
#[settings(validate = check_database)]
struct Database {
    #[setting(env = "DATABASE_URL")]
    url: String,
    #[setting(default = 5)]
    pool: u32,
    password: Option<Secret<String>>,
}

fn check(config: &Config) -> Result<(), Violations> {
    let mut v = Violations::new();
    v.check(config.port >= 1024, "port", "must be 1024 or above");
    v.check(config.workers <= 64, "workers", "must be 64 or fewer");
    v.into_result()
}

fn check_database(database: &Database) -> Result<(), Violations> {
    let mut v = Violations::new();
    v.check(database.pool > 0, "pool", "must be at least 1");
    v.check(
        database.url.starts_with("postgres://"),
        "url",
        "must start with postgres://",
    );
    v.into_result()
}

#[test]
fn every_bad_and_missing_value_is_reported_at_once() {
    let error = Config::builder()
        .env_vars([("APP_PORT", "eighty"), ("APP_DATABASE__POOL", "-1")])
        .load()
        .unwrap_err();
    let keys: Vec<&str> = error.problems().iter().filter_map(Problem::key).collect();
    assert_eq!(keys, ["port", "workers", "database.url", "database.pool"]);
    assert_eq!(
        error.to_string(),
        "cannot load settings, 4 problems:\n  \
         - port: invalid value: string \"eighty\", expected u16 (environment variable APP_PORT)\n  \
         - workers: missing; set it in a config file or with APP_WORKERS\n  \
         - database.url: missing; set it in a config file or with DATABASE_URL\n  \
         - database.pool: invalid value: integer `-1`, expected u32 \
         (environment variable APP_DATABASE__POOL)"
    );
}

#[test]
fn a_bad_value_in_a_file_names_the_file_and_line() {
    let dir = TempDir::new();
    let file = dir.write(
        "app.toml",
        "workers = 2\n\n[database]\nurl = \"postgres://x\"\npool = \"many\"\n",
    );
    let error = Config::builder()
        .env_vars(NONE)
        .file(&file)
        .load()
        .unwrap_err();
    match error.problems() {
        [problem] => {
            assert_eq!(problem.key(), Some("database.pool"));
            assert_eq!(
                problem.origin(),
                Some(&Origin::File {
                    path: file.clone(),
                    line: Some(5)
                })
            );
            assert!(
                problem
                    .to_string()
                    .ends_with(&format!("({}, line 5)", file.display())),
                "{problem}"
            );
        }
        other => panic!("unexpected problems: {other:?}"),
    }
}

#[test]
fn validation_errors_name_the_key_and_its_source() {
    let dir = TempDir::new();
    let file = dir.write("app.yaml", "workers: 99\ndatabase:\n  pool: 0\n");
    let error = Config::builder()
        .env_vars([("APP_PORT", "80"), ("DATABASE_URL", "mysql://x")])
        .file(&file)
        .load()
        .unwrap_err();
    let problems: Vec<(Option<&str>, Option<&Origin>)> = error
        .problems()
        .iter()
        .map(|p| {
            assert!(matches!(p, Problem::Invalid { .. }), "{p}");
            (p.key(), p.origin())
        })
        .collect();
    let file_at = |line| Origin::File {
        path: file.clone(),
        line: Some(line),
    };
    assert_eq!(
        problems,
        [
            (Some("database.pool"), Some(&file_at(3))),
            (
                Some("database.url"),
                Some(&Origin::Env {
                    var: "DATABASE_URL".into()
                })
            ),
            (
                Some("port"),
                Some(&Origin::Env {
                    var: "APP_PORT".into()
                })
            ),
            (Some("workers"), Some(&file_at(1))),
        ]
    );
    assert!(
        error
            .to_string()
            .contains("port: must be 1024 or above (environment variable APP_PORT)"),
        "{error}"
    );
}

#[test]
fn a_violation_of_a_default_says_so() {
    #[derive(Debug, Deserialize, Settings)]
    #[settings(validate = never)]
    struct Strict {
        #[setting(default = 1)]
        level: u8,
    }
    fn never(_: &Strict) -> Result<(), Violations> {
        let mut v = Violations::new();
        v.add("level", "is never right");
        v.into_result()
    }
    let error = Strict::builder().env_vars(NONE).load().unwrap_err();
    assert_eq!(
        error.to_string(),
        "cannot load settings: level: is never right (default)"
    );
}

#[test]
fn validation_waits_for_well_typed_values() {
    // The validator would refuse port 80, but a type error comes first.
    let error = Config::builder()
        .env_vars([
            ("APP_PORT", "x"),
            ("APP_WORKERS", "1"),
            ("DATABASE_URL", "postgres://"),
        ])
        .load()
        .unwrap_err();
    assert!(
        matches!(error.problems(), [Problem::Value { .. }]),
        "{error}"
    );
}

#[test]
fn source_errors_are_all_reported_before_values_are_read() {
    let dir = TempDir::new();
    let file = dir.write("app.toml", "= broken\n");
    let error = Config::builder()
        .env_vars(NONE)
        .file(file)
        .dotenv_contents("not valid\n")
        .load()
        .unwrap_err();
    assert_eq!(error.problems().len(), 2, "{error}");
    assert!(
        error
            .problems()
            .iter()
            .all(|p| matches!(p, Problem::Syntax { .. }))
    );
}

#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Secrets {
    api_key: Secret<String>,
    pin: Secret<u16>,
    #[setting(secret)]
    tokens: Vec<u32>,
}

#[test]
fn secrets_mask_in_debug_and_display() {
    let secrets = Secrets::builder()
        .env_vars([
            ("APP_API_KEY", "hunter2"),
            ("APP_PIN", "1234"),
            ("APP_TOKENS", "1, 2"),
        ])
        .load()
        .unwrap();
    let shown = format!("{secrets:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(shown.contains("api_key: Secret([redacted])"), "{shown}");
    assert_eq!(secrets.api_key.to_string(), "[redacted]");
    assert_eq!(secrets.api_key.expose(), "hunter2");
    assert_eq!(*secrets.pin.expose(), 1234);
}

#[test]
fn secret_values_are_kept_out_of_error_messages() {
    let error = Secrets::builder()
        .env_vars([
            ("APP_API_KEY", "fine"),
            ("APP_PIN", "hunter2"),
            ("APP_TOKENS", "[7, swordfish]"),
        ])
        .load()
        .unwrap_err();
    let shown = error.to_string();
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(!shown.contains("swordfish"), "{shown}");
    assert!(
        shown.contains("pin: invalid value: a string, expected u16"),
        "{shown}"
    );
    assert!(
        shown.contains("tokens: invalid value: a string, expected u32"),
        "{shown}"
    );
}

#[test]
fn secrets_that_serde_escapes_are_still_hidden() {
    let error = Secrets::builder()
        .env_vars([
            ("APP_API_KEY", "fine"),
            ("APP_PIN", "private\"key\\with\nnewline"),
            ("APP_TOKENS", "[\"pri\\\"vate\"]"),
        ])
        .load()
        .unwrap_err();
    let shown = error.to_string();
    assert!(!shown.contains("private"), "{shown}");
    assert!(!shown.contains("pri"), "{shown}");
    assert!(
        shown.contains("pin: invalid value: a string, expected u16"),
        "{shown}"
    );
}

#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Vault {
    #[setting(nested, secret)]
    credentials: Credentials,
}

#[derive(Debug, Deserialize, Settings)]
struct Credentials {
    #[setting(default = String::from("default-key-id"))]
    key_id: String,
    pin: u16,
}

#[test]
fn a_secret_nested_struct_hides_every_setting_in_it() {
    let builder = Vault::builder().env_vars([("APP_CREDENTIALS__PIN", "open-sesame")]);
    let shown = builder.load().unwrap_err().to_string();
    assert!(!shown.contains("open-sesame"), "{shown}");
    assert!(
        shown.contains("credentials.pin: invalid value: a string"),
        "{shown}"
    );

    let listing = builder.explain().unwrap().to_string();
    assert!(!listing.contains("open-sesame"), "{listing}");
    assert!(!listing.contains("default-key-id"), "{listing}");
    assert!(
        listing.contains("credentials.key_id = [redacted]"),
        "{listing}"
    );

    let template = Vault::template();
    assert!(!template.contains("default-key-id"), "{template}");
    assert!(template.contains("\n#key_id = \"\"\n"), "{template}");
}

#[test]
fn the_builder_debug_hides_dotenv_contents_and_variables() {
    let builder = Secrets::builder()
        .env_vars([("APP_API_KEY", "hunter2")])
        .dotenv_contents("APP_PIN=swordfish\n");
    let shown = format!("{builder:?}");
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(!shown.contains("swordfish"), "{shown}");
    assert!(shown.contains("given as a string"), "{shown}");
}

#[test]
fn a_bad_shape_for_a_secret_nested_struct_is_hidden() {
    let origin = Origin::Custom {
        name: "test".into(),
    };
    let mut layer = sokkel_settings::Value::map(origin.clone());
    layer.insert(
        "credentials",
        sokkel_settings::Value::string("private-token", origin),
    );
    let shown = Vault::builder()
        .env_vars(NONE)
        .provider(layer)
        .load()
        .unwrap_err()
        .to_string();
    assert!(!shown.contains("private-token"), "{shown}");
    assert!(
        shown.contains("credentials: invalid type: a string"),
        "{shown}"
    );
}

#[test]
fn keys_inside_a_secret_map_are_hidden() {
    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    struct Mapped {
        values: Secret<std::collections::BTreeMap<u16, String>>,
    }
    let shown = Mapped::builder()
        .env_vars([("APP_VALUES", "{ private-token = foo }")])
        .load()
        .unwrap_err()
        .to_string();
    assert!(!shown.contains("private-token"), "{shown}");
    assert!(
        shown.contains("values: invalid value: a string, expected u16"),
        "{shown}"
    );
}

#[test]
fn a_dotenv_syntax_error_does_not_quote_the_value() {
    let shown = Secrets::builder()
        .env_vars(NONE)
        .dotenv_contents("APP_API_KEY=\"prefix\"private-suffix\n")
        .load()
        .unwrap_err()
        .to_string();
    assert!(!shown.contains("private-suffix"), "{shown}");
    assert!(
        shown.contains("line 1: unexpected text after the closing quote"),
        "{shown}"
    );
}

#[test]
fn a_missing_field_inside_a_secret_map_is_hidden() {
    #[derive(Debug, Deserialize)]
    struct Item {
        required: u8,
    }
    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    struct Mapped {
        values: Secret<std::collections::BTreeMap<String, Item>>,
    }
    let error = Mapped::builder()
        .env_vars([("APP_VALUES", "{ private-token = {} }")])
        .load()
        .unwrap_err();
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("private-token"), "{shown}");
    assert!(
        error
            .to_string()
            .contains("values: a field inside it is missing"),
        "{error}"
    );
}

#[test]
fn a_field_with_its_own_deserializer_is_checked_as_serde_would() {
    fn length<'de, D: serde::Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
        String::deserialize(d).map(|s| s.len())
    }
    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    struct Custom {
        #[serde(deserialize_with = "length")]
        name_length: usize,
        port: u16,
    }
    let error = Custom::builder()
        .env_vars([("APP_NAME_LENGTH", "hello"), ("APP_PORT", "x")])
        .load()
        .unwrap_err();
    let keys: Vec<&str> = error.problems().iter().filter_map(Problem::key).collect();
    assert_eq!(keys, ["port"], "{error}");
    let custom = Custom::builder()
        .env_vars([("APP_NAME_LENGTH", "hello"), ("APP_PORT", "1")])
        .load()
        .unwrap();
    assert_eq!(custom.name_length, 5);
}

#[test]
fn a_secret_default_that_cannot_be_written_is_hidden() {
    #[derive(Debug, Deserialize, Settings)]
    struct Big {
        #[setting(default = Secret::new(u64::MAX))]
        token: Secret<u64>,
    }
    let error = Big::builder().env_vars(NONE).load().unwrap_err();
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains(&u64::MAX.to_string()), "{shown}");
    assert!(
        shown.contains("token: the default cannot be used (details hidden"),
        "{shown}"
    );
}

#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct StrictVault {
    #[setting(nested, secret)]
    credentials: StrictCredentials,
}

#[derive(Debug, Deserialize, Settings)]
#[serde(deny_unknown_fields)]
struct StrictCredentials {
    #[setting(default = 1)]
    pin: u16,
}

fn layer_with_unknown_secret_key() -> sokkel_settings::Value {
    let origin = Origin::Custom {
        name: "test".into(),
    };
    let mut layer = sokkel_settings::Value::map(origin.clone());
    layer.insert(
        "credentials.private-token",
        sokkel_settings::Value::string("x", origin),
    );
    layer
}

#[test]
fn an_unknown_key_inside_a_secret_struct_is_hidden() {
    let error = StrictVault::builder()
        .env_vars(NONE)
        .provider(layer_with_unknown_secret_key())
        .load()
        .unwrap_err();
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("private-token"), "{shown}");
    assert!(
        error
            .to_string()
            .contains("credentials: an unknown field, expected `pin`"),
        "{error}"
    );

    let explanation = StrictVault::builder()
        .env_vars(NONE)
        .provider(layer_with_unknown_secret_key())
        .explain()
        .unwrap();
    let shown = explanation.to_string();
    assert!(!shown.contains("private-token"), "{shown}");
    let unknown: Vec<&str> = explanation
        .unknown()
        .iter()
        .map(|k| k.key.as_str())
        .collect();
    assert_eq!(unknown, ["credentials.[redacted]"]);
}

type Pin = Secret<u16>;

#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Aliased {
    pin: Pin,
    spare: Option<Pin>,
}

#[test]
fn a_secret_behind_an_alias_is_still_hidden() {
    let shown = Aliased::builder()
        .env_vars([("APP_PIN", "open-sesame"), ("APP_SPARE", "also-secret")])
        .load()
        .unwrap_err()
        .to_string();
    assert!(!shown.contains("open-sesame"), "{shown}");
    assert!(!shown.contains("also-secret"), "{shown}");

    let explanation = Aliased::builder()
        .env_vars([("APP_PIN", "1234"), ("APP_SPARE", "5678")])
        .explain()
        .unwrap();
    assert_eq!(
        explanation.get("pin").unwrap().value.as_deref(),
        Some("[redacted]")
    );
    assert_eq!(
        explanation.get("spare").unwrap().value.as_deref(),
        Some("[redacted]")
    );
    assert!(explanation.get("pin").unwrap().secret);
}
