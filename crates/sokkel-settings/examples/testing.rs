//! Testing code that loads settings, without reading or changing the
//! machine's environment or files.
//!
//! ```sh
//! cargo run --example testing     # runs the checks as a program
//! cargo test --example testing    # runs them as tests
//! ```

use serde::Deserialize;
use sokkel_settings::{Builder, Origin, Problem, Settings, Source, Value};

/// Settings for a service.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_", config_file = "app.toml", dotenv = ".env")]
struct Config {
    /// The port to listen on.
    #[setting(default = 8080)]
    port: u16,
    /// Where the database is.
    #[setting(env = "DATABASE_URL")]
    database_url: String,
}

/// The builder every test starts from: no process environment, and none
/// of the files the struct names.
fn hermetic() -> Builder<Config> {
    Config::builder().no_env().no_file().no_dotenv()
}

/// A value tree standing in for a config file.
fn file(entries: &[(&str, &str)]) -> Value {
    let origin = Origin::Custom {
        name: "test file".into(),
    };
    let mut root = Value::map(origin.clone());
    for (key, value) in entries {
        root.insert(key, Value::string(*value, origin.clone()));
    }
    root
}

fn defaults_apply() -> Result<(), String> {
    let config = hermetic()
        .env_vars([("DATABASE_URL", "postgres://db")])
        .load()
        .map_err(|e| e.to_string())?;
    check(config.port == 8080, "the default port")
}

fn environment_beats_the_file() -> Result<(), String> {
    let config = hermetic()
        .sources([
            Source::Defaults,
            Source::provider(file(&[("port", "9000")])),
            Source::Env,
        ])
        .env_vars([("APP_PORT", "9001"), ("DATABASE_URL", "postgres://db")])
        .load()
        .map_err(|e| e.to_string())?;
    check(config.port == 9001, "the environment over the file")
}

fn dotenv_only_fills_gaps() -> Result<(), String> {
    let config = hermetic()
        .dotenv_contents("APP_PORT=7000\nDATABASE_URL=postgres://dotenv\n")
        .env_vars([("DATABASE_URL", "postgres://env")])
        .load()
        .map_err(|e| e.to_string())?;
    check(config.port == 7000, "the port from .env")?;
    check(
        config.database_url == "postgres://env",
        "the environment over .env",
    )
}

fn a_missing_setting_names_its_variable() -> Result<(), String> {
    let Err(error) = hermetic().load() else {
        return Err("loaded without a database URL".into());
    };
    let named = error.problems().iter().any(|problem| {
        matches!(problem, Problem::Missing { key, env } if key == "database_url" && env == &["DATABASE_URL"])
    });
    check(named, "the missing database URL")
}

fn check(ok: bool, what: &str) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(format!("wrong: {what}"))
    }
}

/// A named check, run by `main` and by the test.
type Check = (&'static str, fn() -> Result<(), String>);

const CHECKS: [Check; 4] = [
    ("defaults apply", defaults_apply),
    ("the environment beats the file", environment_beats_the_file),
    (".env only fills gaps", dotenv_only_fills_gaps),
    (
        "a missing setting names its variable",
        a_missing_setting_names_its_variable,
    ),
];

fn main() {
    let mut failed = 0;
    for (name, run) in CHECKS {
        match run() {
            Ok(()) => println!("ok    {name}"),
            Err(why) => {
                failed += 1;
                println!("FAIL  {name}: {why}");
            }
        }
    }
    std::process::exit(i32::from(failed > 0));
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_check_passes() {
        for (name, run) in super::CHECKS {
            assert_eq!(run(), Ok(()), "{name}");
        }
    }
}
