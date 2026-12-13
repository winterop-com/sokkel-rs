//! A `settings` command: list every setting with its value and source,
//! print an example config file in each format, or check that loading works.
//!
//! ```sh
//! cargo run --example explain                # the current settings
//! APP_PORT=9000 cargo run --example explain
//! cargo run --example explain -- toml        # app.example.toml
//! cargo run --example explain -- yaml        # app.example.yaml
//! cargo run --example explain -- env         # .env.example
//! cargo run --example explain -- check       # load, and say whether it works
//! ```

use serde::Deserialize;
use sokkel_settings::{Format, Secret, Settings};

/// Settings for the billing service.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_", config_file = "app.toml", dotenv = ".env")]
struct Config {
    /// The port to listen on.
    #[setting(default = 8080)]
    port: u16,
    /// The key for the payments API.
    api_key: Option<Secret<String>>,
    /// The database.
    #[setting(nested)]
    database: Database,
}

/// How to reach the database.
#[derive(Debug, Deserialize, Settings)]
struct Database {
    /// Where the database is.
    #[setting(alias = "DATABASE_URL")]
    url: Option<String>,
    /// How many connections to keep.
    #[setting(default = 5)]
    pool: u32,
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        // `template` is the TOML file too, kept as the older name.
        Some("toml" | "template") => print!("{}", Config::template()),
        Some("yaml") => print!("{}", Config::template_for(Format::Yaml)),
        Some("env") => print!("{}", Config::env_template()),
        Some("check") => match Config::load() {
            Ok(config) => println!(
                "ok: port {}, database {}, pool {}, api key {}",
                config.port,
                config.database.url.as_deref().unwrap_or("not set"),
                config.database.pool,
                if config.api_key.is_some() {
                    "set"
                } else {
                    "not set"
                },
            ),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(2);
            }
        },
        _ => match Config::builder().explain() {
            // `explain` does not deserialize, so it works even when loading
            // would fail: the place to look when it does.
            Ok(listing) => print!("{listing}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(2);
            }
        },
    }
}
