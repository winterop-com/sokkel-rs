//! Every built-in source at once, and how they stack: defaults, then
//! `.env`, then the config file, then the secrets directory, then the
//! environment. The listing at the end shows where each value came from.
//!
//! ```sh
//! cargo run --example layered
//! ```

use std::path::PathBuf;

use serde::Deserialize;
use sokkel_settings::{Secret, Settings};

/// Settings for a service.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_", config_env = "APP_CONFIG")]
struct Config {
    /// The port to listen on.
    #[setting(default = 8080)]
    port: u16,
    /// How much to log.
    #[setting(default = String::from("info"))]
    log_level: String,
    /// The name shown in logs.
    #[setting(default = String::from("service"))]
    name: String,
    /// The database.
    #[setting(nested)]
    database: Database,
}

/// How to reach the database.
#[derive(Debug, Deserialize, Settings)]
struct Database {
    /// Where the database is.
    url: String,
    /// How many connections to keep.
    #[setting(default = 5)]
    pool: u32,
    /// The database password.
    password: Secret<String>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!(
        "sokkel-settings-example-layered-{}",
        std::process::id()
    ));
    let secrets = dir.join("secrets");
    std::fs::create_dir_all(&secrets)?;

    // 2. A .env file for local development: fills gaps only.
    let dotenv = dir.join(".env");
    std::fs::write(&dotenv, "APP_LOG_LEVEL=debug\nAPP_PORT=7000\n")?;

    // 3. The config file, chosen through APP_CONFIG.
    let file: PathBuf = dir.join("staging.toml");
    std::fs::write(
        &file,
        "port = 9000\nname = \"billing\"\n\n[database]\nurl = \"postgres://db.staging/app\"\npool = 20\n",
    )?;

    // 4. A secrets directory, as a container runtime mounts it.
    std::fs::write(secrets.join("APP_DATABASE__PASSWORD"), "hunter2\n")?;

    // 5. The environment; passed in here so the example does not depend on
    //    the machine. A program would leave `env_vars` out.
    let file_name = file.to_string_lossy().into_owned();
    let builder = Config::builder()
        .dotenv(&dotenv)
        .secrets_dir(&secrets)
        .env_vars([
            ("APP_CONFIG", file_name.as_str()),
            ("APP_DATABASE__POOL", "40"),
        ]);

    let config = builder.load()?;
    let db = &config.database;
    println!(
        "{} on port {}, logging at {}; database {} (pool {}, password of {} characters)\n",
        config.name,
        config.port,
        config.log_level,
        db.url,
        db.pool,
        db.password.expose().len()
    );
    println!("{}", builder.explain()?);

    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
