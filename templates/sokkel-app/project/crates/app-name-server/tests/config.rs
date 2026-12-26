//! The server's settings: where each value comes from, the config files it
//! reads and refuses, secrets kept out of the listing, and the example
//! files at the repository's root kept current. None of these needs the
//! database.

// Tests may unwrap and panic: a panic is how a test fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

use app_name_server::config::{self, Settings, TemplateFormat};

/// A fresh, empty directory for one test.
fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("app-name-config-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The environment a test gives: these variables and nothing else, with
/// the secrets directory inside `dir` so the machine's is never read.
fn env(dir: &Path, vars: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut all = vec![(
        "APP_NAME_SECRETS_DIR".to_owned(),
        dir.join("secrets").display().to_string(),
    )];
    all.extend(vars.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    all
}

fn load(dir: &Path, vars: &[(&str, &str)]) -> Settings {
    let (builder, _) = config::builder_in(dir, Some(env(dir, vars))).unwrap();
    builder.load().unwrap()
}

const URL: (&str, &str) = ("DATABASE_URL", "postgres://user:hunter2@db.internal/app");

#[test]
fn the_defaults_need_only_a_database() {
    let d = dir("defaults");
    let s = load(&d, &[URL]);
    assert_eq!(s.server.listen, "127.0.0.1:8080");
    assert_eq!(s.database.max_connections, 10);

    let (builder, _) = config::builder_in(&d, Some(env(&d, &[]))).unwrap();
    let error = builder.load().unwrap_err().to_string();
    assert!(
        error.contains("database.url: missing") && error.contains("DATABASE_URL"),
        "{error}"
    );
}

#[test]
fn the_api_reference_is_off_unless_a_setting_turns_it_on() {
    let d = dir("api-reference");
    assert!(!load(&d, &[URL]).server.api_reference);
    let on = load(&d, &[URL, ("APP_NAME_SERVER__API_REFERENCE", "true")]);
    assert!(on.server.api_reference);
}

#[test]
fn the_stop_gets_25_seconds_unless_a_setting_changes_it() {
    let d = dir("stop");
    assert_eq!(load(&d, &[URL]).server.stop_seconds, 25);
    let short = load(&d, &[URL, ("APP_NAME_SERVER__STOP_SECONDS", "5")]);
    assert_eq!(short.server.stop_seconds, 5);
}

#[test]
fn the_file_beats_dotenv_and_the_environment_beats_the_file() {
    let d = dir("precedence");
    std::fs::write(
        d.join(".env"),
        "APP_NAME_SERVER__LISTEN=127.0.0.1:7000\nAPP_NAME_TELEMETRY__ENVIRONMENT=from-dotenv\n",
    )
    .unwrap();
    std::fs::write(
        d.join("app-name.toml"),
        "[server]\nlisten = \"127.0.0.1:8000\"\n\n[database]\nmax_connections = 5\n",
    )
    .unwrap();
    let s = load(&d, &[URL, ("APP_NAME_SERVER__LISTEN", "127.0.0.1:9000")]);
    assert_eq!(s.server.listen, "127.0.0.1:9000", "the environment wins");
    assert_eq!(s.database.max_connections, 5, "the file beats the default");
    assert_eq!(
        s.telemetry.environment.as_deref(),
        Some("from-dotenv"),
        ".env fills a gap"
    );
}

#[test]
fn the_secrets_directory_beats_the_file() {
    let d = dir("secrets");
    std::fs::create_dir_all(d.join("secrets")).unwrap();
    std::fs::write(d.join("secrets/APP_NAME_DATABASE__PASSWORD"), "from-secrets\n").unwrap();
    std::fs::write(d.join("app-name.toml"), "[database]\npassword = \"from-file\"\n").unwrap();
    let s = load(&d, &[URL]);
    assert_eq!(
        s.database.password.as_ref().unwrap().expose(),
        "from-secrets"
    );
}

#[test]
fn a_yaml_file_is_read_when_it_is_the_only_one_and_both_are_refused() {
    let d = dir("yaml");
    std::fs::write(d.join("app-name.yaml"), "server:\n  listen: 127.0.0.1:8001\n").unwrap();
    assert_eq!(load(&d, &[URL]).server.listen, "127.0.0.1:8001");

    std::fs::write(d.join("app-name.toml"), "").unwrap();
    let message = config::builder_in(&d, Some(env(&d, &[URL])))
        .unwrap_err()
        .to_string();
    assert!(message.contains("APP_NAME_CONFIG"), "{message}");
}

#[test]
fn explain_redacts_secrets_and_names_each_source() {
    let d = dir("explain");
    std::fs::write(d.join("app-name.toml"), "[server]\nlisten = \"127.0.0.1:8000\"\n").unwrap();
    let (builder, sources) = config::builder_in(
        &d,
        Some(env(&d, &[URL, ("APP_NAME_DATABASE__PASSWORD", "s3cr3t")])),
    )
    .unwrap();
    let shown = config::explain(&builder, &sources).unwrap();
    for secret in ["hunter2", "s3cr3t", "db.internal"] {
        assert!(!shown.contains(secret), "{secret} is shown:\n{shown}");
    }
    assert!(
        shown.contains("database.url = [redacted]\n  from environment variable DATABASE_URL"),
        "{shown}"
    );
    assert!(shown.contains("app-name.toml, line 2"), "{shown}");
}

#[test]
fn the_binary_explains_and_writes_templates() {
    let d = dir("binary");
    std::fs::write(d.join("app-name.toml"), "[database]\nmax_connections = 7\n").unwrap();
    let run = |args: &[&str], vars: &[(&str, &str)]| {
        Command::new(env!("CARGO_BIN_EXE_app-name"))
            .args(args)
            .current_dir(&d)
            .env_clear()
            .envs(env(&d, vars))
            .output()
            .unwrap()
    };
    let out = run(&["config", "explain"], &[URL]);
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{stdout}");
    assert!(stdout.starts_with("Config file: app-name.toml\n"), "{stdout}");
    assert!(
        stdout.contains("database.max_connections = 7\n  from app-name.toml, line 2"),
        "{stdout}"
    );

    let out = run(&["config", "template", "yaml"], &[]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        config::template(TemplateFormat::Yaml)
    );
}

#[test]
fn flags_win_over_every_source() {
    let d = dir("flags");
    let (builder, _) = config::builder_in(
        &d,
        Some(env(&d, &[URL, ("APP_NAME_SERVER__LISTEN", "127.0.0.1:2")])),
    )
    .unwrap();
    let flags = config::Flags {
        listen: Some("127.0.0.1:3".into()),
    };
    assert_eq!(flags.apply(builder).load().unwrap().server.listen, "127.0.0.1:3");
}

#[test]
fn example_files_are_current() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let files = [
        ("app-name.example.toml", config::template(TemplateFormat::Toml)),
        ("app-name.example.yaml", config::template(TemplateFormat::Yaml)),
        (".env.example", config::template(TemplateFormat::Env)),
    ];
    for (name, written) in files {
        let path = root.join(name);
        if std::env::var_os("UPDATE_EXAMPLES").is_some() {
            std::fs::write(&path, &written).unwrap();
        }
        let checked_in = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            checked_in == written,
            "{name} is out of date: run the tests with UPDATE_EXAMPLES=1 \
             (UPDATE_EXAMPLES=1 cargo test -p app-name-server --test config)"
        );
    }
}

#[test]
fn the_example_files_load_as_the_defaults_do() {
    let d = dir("examples");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for name in ["app-name.example.toml", "app-name.example.yaml"] {
        let path = root.join(name).canonicalize().unwrap();
        let named = path.display().to_string();
        let s = load(&d, &[URL, ("APP_NAME_CONFIG", &named)]);
        assert_eq!(s.server.listen, "127.0.0.1:8080", "{name}");
    }
}
