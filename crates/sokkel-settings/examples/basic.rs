//! The smallest useful program: settings with defaults, loaded from the
//! process environment.
//!
//! ```sh
//! cargo run --example basic
//! APP_PORT=9000 APP_NAME="my service" cargo run --example basic
//! APP_PORT=eighty cargo run --example basic   # an error naming the variable
//! ```

use serde::Deserialize;
use sokkel_settings::Settings;

/// Settings for a small web service.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    /// The name shown in logs.
    #[setting(default = String::from("example"))]
    name: String,
    /// The port to listen on.
    #[setting(default = 8080)]
    port: u16,
    /// Log every request.
    #[setting(default)]
    verbose: bool,
}

fn main() {
    // `load` reads the defaults and the environment (and the files the
    // struct names, here none). Every problem is reported at once.
    let config = match Config::load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    println!("{} listens on port {}", config.name, config.port);
    if config.verbose {
        println!("logging every request");
    }
}
