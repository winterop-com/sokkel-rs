//! Each source on its own, and the precedence between them. No test reads
//! or changes the process environment: variables are passed in.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::TempDir;
use serde::Deserialize;
use sokkel_settings::{Origin, Problem, Settings, Source, Value};

/// A service.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_", config_env = "APP_CONFIG")]
struct Config {
    /// The name.
    #[setting(default = String::from("default"))]
    name: String,
    /// The port.
    #[setting(default = 8080)]
    port: u16,
    #[setting(default)]
    debug: bool,
}

const NONE: [(&str, &str); 0] = [];

fn origin_of(builder: &sokkel_settings::Builder<Config>, key: &str) -> Origin {
    builder.layers().unwrap().get(key).unwrap().origin().clone()
}

#[test]
fn defaults_alone() {
    let builder = Config::builder().env_vars(NONE);
    let config = builder.load().unwrap();
    assert_eq!(config.name, "default");
    assert_eq!(config.port, 8080);
    assert!(!config.debug);
    assert_eq!(origin_of(&builder, "port"), Origin::Default);
}

#[test]
fn environment_variables_override_defaults() {
    let config = Config::builder()
        .env_vars([("APP_PORT", "9000"), ("APP_DEBUG", "true")])
        .load()
        .unwrap();
    assert_eq!(config.port, 9000);
    assert!(config.debug);
}

#[test]
fn variable_names_match_in_any_case() {
    let config = Config::builder()
        .env_vars([("app_port", "9001")])
        .load()
        .unwrap();
    assert_eq!(config.port, 9001);
}

#[test]
fn the_exact_name_wins_over_another_case() {
    let config = Config::builder()
        .env_vars([("app_port", "1"), ("APP_PORT", "2"), ("App_Port", "3")])
        .load()
        .unwrap();
    assert_eq!(config.port, 2);
}

#[test]
fn a_toml_file_overrides_defaults() {
    let dir = TempDir::new();
    let file = dir.write("app.toml", "name = \"from toml\"\nport = 7000\n");
    let builder = Config::builder().env_vars(NONE).file(&file);
    let config = builder.load().unwrap();
    assert_eq!(config.name, "from toml");
    assert_eq!(config.port, 7000);
    assert_eq!(
        origin_of(&builder, "port"),
        Origin::File {
            path: file,
            line: Some(2)
        }
    );
}

#[test]
fn a_yaml_file_overrides_defaults() {
    let dir = TempDir::new();
    let file = dir.write("app.yaml", "# comment\nname: from yaml\nport: 7001\n");
    let builder = Config::builder().env_vars(NONE).file(&file);
    let config = builder.load().unwrap();
    assert_eq!(config.name, "from yaml");
    assert_eq!(config.port, 7001);
    assert_eq!(
        origin_of(&builder, "name"),
        Origin::File {
            path: file,
            line: Some(2)
        }
    );
}

#[test]
fn the_yml_extension_is_yaml_too() {
    let dir = TempDir::new();
    let file = dir.write("app.yml", "port: 7002\n");
    let config = Config::builder().env_vars(NONE).file(file).load().unwrap();
    assert_eq!(config.port, 7002);
}

#[test]
fn the_environment_overrides_the_file() {
    let dir = TempDir::new();
    let file = dir.write("app.toml", "port = 7000\nname = \"file\"\n");
    let config = Config::builder()
        .env_vars([("APP_PORT", "9000")])
        .file(file)
        .load()
        .unwrap();
    assert_eq!(config.port, 9000);
    assert_eq!(config.name, "file");
}

#[test]
fn dotenv_is_only_a_fallback() {
    let dir = TempDir::new();
    let file = dir.write("app.toml", "port = 7000\n");
    let dotenv = dir.write(
        ".env",
        "APP_PORT=6000\nAPP_NAME=from dotenv\nAPP_DEBUG=yes\n",
    );
    let builder = Config::builder()
        .env_vars([("APP_DEBUG", "false")])
        .file(file)
        .dotenv(&dotenv);
    let config = builder.load().unwrap();
    // The file beats .env; the environment beats both; .env fills the gap.
    assert_eq!(config.port, 7000);
    assert!(!config.debug);
    assert_eq!(config.name, "from dotenv");
    assert_eq!(
        origin_of(&builder, "name"),
        Origin::DotEnv {
            path: Some(dotenv),
            var: "APP_NAME".into(),
            line: 2
        }
    );
}

#[test]
fn dotenv_does_not_touch_the_process_environment() {
    let var = "SOKKEL_SETTINGS_TEST_DOTENV_ONLY_7F3A";
    assert!(std::env::var_os(var).is_none());
    #[derive(Debug, Deserialize, Settings)]
    struct Only {
        #[setting(env = "SOKKEL_SETTINGS_TEST_DOTENV_ONLY_7F3A")]
        value: String,
    }
    let dir = TempDir::new();
    let dotenv = dir.write(".env", &format!("export {var}=from-file\n"));
    let only = Only::builder()
        .env_vars(NONE)
        .dotenv(dotenv)
        .load()
        .unwrap();
    assert_eq!(only.value, "from-file");
    assert!(std::env::var_os(var).is_none());
}

#[test]
fn dotenv_contents_can_be_given_as_a_string() {
    let config = Config::builder()
        .env_vars(NONE)
        .dotenv_contents("# local\nAPP_PORT = \"6500\"\n")
        .load()
        .unwrap();
    assert_eq!(config.port, 6500);
}

#[test]
fn a_missing_dotenv_file_is_fine() {
    let dir = TempDir::new();
    let config = Config::builder()
        .env_vars(NONE)
        .dotenv(dir.path().join(".env"))
        .load()
        .unwrap();
    assert_eq!(config.port, 8080);
}

#[test]
fn a_malformed_dotenv_file_is_an_error_with_its_lines() {
    let dir = TempDir::new();
    let dotenv = dir.write(".env", "APP_PORT=1\nnonsense\n2BAD=x\n");
    let error = Config::builder()
        .env_vars(NONE)
        .dotenv(&dotenv)
        .load()
        .unwrap_err();
    let lines: Vec<Option<usize>> = error
        .problems()
        .iter()
        .map(|p| match p {
            Problem::Syntax { line, path, .. } => {
                assert_eq!(path.as_ref(), Some(&dotenv));
                *line
            }
            other => panic!("unexpected problem: {other}"),
        })
        .collect();
    assert_eq!(lines, [Some(2), Some(3)]);
}

#[test]
fn the_config_variable_names_the_file() {
    let dir = TempDir::new();
    let file = dir.write("other.yaml", "port: 7100\n");
    let config = Config::builder()
        .env_vars([("APP_CONFIG", file.to_str().unwrap())])
        .optional_file(dir.path().join("ignored.toml"))
        .load()
        .unwrap();
    assert_eq!(config.port, 7100);
}

#[test]
fn the_config_variable_can_come_from_dotenv() {
    let dir = TempDir::new();
    let file = dir.write("from-dotenv.toml", "port = 7200\n");
    let config = Config::builder()
        .env_vars(NONE)
        .dotenv_contents(format!("APP_CONFIG={}\n", file.display()))
        .load()
        .unwrap();
    assert_eq!(config.port, 7200);
}

#[test]
fn a_file_named_by_the_variable_must_exist() {
    let dir = TempDir::new();
    let missing = dir.path().join("missing.toml");
    let error = Config::builder()
        .env_vars([("APP_CONFIG", missing.to_str().unwrap())])
        .load()
        .unwrap_err();
    match error.problems() {
        [Problem::NotFound { path, via }] => {
            assert_eq!(path, &missing);
            assert_eq!(via.as_deref(), Some("APP_CONFIG"));
        }
        other => panic!("unexpected problems: {other:?}"),
    }
    assert!(error.to_string().contains("named by APP_CONFIG"), "{error}");
}

#[test]
fn a_missing_optional_file_is_fine() {
    let dir = TempDir::new();
    let config = Config::builder()
        .env_vars(NONE)
        .optional_file(dir.path().join("absent.toml"))
        .load()
        .unwrap();
    assert_eq!(config.port, 8080);
}

#[test]
fn a_missing_required_file_is_an_error() {
    let dir = TempDir::new();
    let error = Config::builder()
        .env_vars(NONE)
        .file(dir.path().join("absent.toml"))
        .load()
        .unwrap_err();
    assert!(matches!(
        error.problems(),
        [Problem::NotFound { via: None, .. }]
    ));
}

#[test]
fn a_malformed_optional_file_is_still_an_error() {
    let dir = TempDir::new();
    let file = dir.write("bad.toml", "port = 1\nname = \n");
    let error = Config::builder()
        .env_vars(NONE)
        .optional_file(&file)
        .load()
        .unwrap_err();
    match error.problems() {
        [Problem::Syntax { path, line, .. }] => {
            assert_eq!(path.as_ref(), Some(&file));
            assert_eq!(*line, Some(2));
        }
        other => panic!("unexpected problems: {other:?}"),
    }
}

#[test]
fn malformed_yaml_is_an_error() {
    let dir = TempDir::new();
    let file = dir.write("bad.yaml", "port: [1, 2\n");
    let error = Config::builder()
        .env_vars(NONE)
        .file(file)
        .load()
        .unwrap_err();
    assert!(
        matches!(error.problems(), [Problem::Syntax { .. }]),
        "{error}"
    );
}

#[test]
fn an_unknown_extension_is_an_error() {
    let dir = TempDir::new();
    let file = dir.write("app.json", "{}");
    let error = Config::builder()
        .env_vars(NONE)
        .file(file)
        .load()
        .unwrap_err();
    assert!(matches!(error.problems(), [Problem::UnknownFormat { .. }]));
}

#[test]
fn sources_can_be_reordered() {
    let dir = TempDir::new();
    let file = dir.write("app.toml", "port = 7000\n");
    let config = Config::builder()
        .env_vars([("APP_PORT", "9000")])
        .file(file)
        .sources([Source::Defaults, Source::Env, Source::File])
        .load()
        .unwrap();
    assert_eq!(config.port, 7000);
}

#[test]
fn a_source_left_out_is_not_read() {
    let config = Config::builder()
        .env_vars([("APP_PORT", "9000")])
        .sources([Source::Defaults])
        .load()
        .unwrap();
    assert_eq!(config.port, 8080);
}

#[test]
fn a_custom_provider_sits_on_top() {
    let origin = Origin::Custom {
        name: "vault".into(),
    };
    let mut layer = Value::map(origin.clone());
    layer.insert("port", Value::string("5555", origin.clone()));
    let builder = Config::builder()
        .env_vars([("APP_PORT", "9000")])
        .provider(layer);
    assert_eq!(builder.load().unwrap().port, 5555);
    assert_eq!(origin_of(&builder, "port"), origin);
}

#[test]
fn a_custom_provider_can_be_placed_lower() {
    let origin = Origin::Custom {
        name: "base".into(),
    };
    let mut layer = Value::map(origin.clone());
    layer.insert("port", Value::string("5555", origin));
    let config = Config::builder()
        .env_vars([("APP_PORT", "9000")])
        .sources([Source::Defaults, Source::provider(layer), Source::Env])
        .load()
        .unwrap();
    assert_eq!(config.port, 9000);
}

#[test]
fn a_failing_provider_is_reported() {
    struct Broken;
    impl sokkel_settings::Provider for Broken {
        fn name(&self) -> String {
            "remote store".into()
        }
        fn provide(&self) -> Result<Value, String> {
            Err("unreachable".into())
        }
    }
    let error = Config::builder()
        .env_vars(NONE)
        .provider(Broken)
        .load()
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "cannot load settings: remote store: unreachable"
    );
}

#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct WithSecrets {
    #[setting(nested)]
    database: Database,
}

#[derive(Debug, Deserialize, Settings)]
struct Database {
    password: sokkel_settings::Secret<String>,
    #[setting(alias = "DB_TOKEN")]
    token: Option<String>,
    #[setting(default = 5)]
    pool: u8,
}

#[test]
fn the_secrets_directory_supplies_settings_by_file_name() {
    let dir = TempDir::new();
    let password = dir.write("app_database__password", "s3cret\n");
    dir.write("DB_TOKEN", "tok\r\n");
    dir.write("UNRELATED", "x");
    let builder = WithSecrets::builder()
        .env_vars(NONE)
        .secrets_dir(dir.path());
    let loaded = builder.load().unwrap();
    assert_eq!(loaded.database.password.expose(), "s3cret");
    assert_eq!(loaded.database.token.as_deref(), Some("tok"));
    assert_eq!(
        builder
            .layers()
            .unwrap()
            .get("database.password")
            .unwrap()
            .origin(),
        &Origin::SecretFile { path: password }
    );
}

#[test]
fn the_environment_overrides_the_secrets_directory() {
    let dir = TempDir::new();
    dir.write("APP_DATABASE__PASSWORD", "from-file");
    let loaded = WithSecrets::builder()
        .env_vars([("APP_DATABASE__PASSWORD", "from-env")])
        .secrets_dir(dir.path())
        .load()
        .unwrap();
    assert_eq!(loaded.database.password.expose(), "from-env");
}

#[test]
fn a_missing_secrets_directory_is_fine() {
    let dir = TempDir::new();
    let loaded = WithSecrets::builder()
        .env_vars([("APP_DATABASE__PASSWORD", "x")])
        .secrets_dir(dir.path().join("absent"))
        .load()
        .unwrap();
    assert_eq!(loaded.database.pool, 5);
}

#[test]
fn the_full_order_holds_for_one_key() {
    // Each source sets `name`; removing the top one each time shows the
    // next in line.
    let dir = TempDir::new();
    let file = dir.write("app.toml", "name = \"file\"\n");
    let secrets = TempDir::new();
    secrets.write("APP_NAME", "secret-file");
    let load = |env: &[(&str, &str)], sources: Vec<Source>| {
        Config::builder()
            .env_vars(env.iter().copied())
            .dotenv_contents("APP_NAME=dotenv\n")
            .file(&file)
            .secrets_dir(secrets.path())
            .sources(sources)
            .load()
            .unwrap()
            .name
    };
    let all = Source::default_order();
    assert_eq!(load(&[("APP_NAME", "env")], all.clone()), "env");
    assert_eq!(load(&[], all), "secret-file");
    assert_eq!(
        load(&[], vec![Source::Defaults, Source::DotEnv, Source::File]),
        "file"
    );
    assert_eq!(load(&[], vec![Source::Defaults, Source::DotEnv]), "dotenv");
    assert_eq!(load(&[], vec![Source::Defaults]), "default");
}
