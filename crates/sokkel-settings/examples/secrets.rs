//! Secrets: `Secret<T>` keeps values out of logs and error messages, and a
//! secrets directory supplies them the way Docker and Kubernetes mount
//! them, one file per setting.
//!
//! ```sh
//! cargo run --example secrets
//! ```

use std::path::PathBuf;

use serde::Deserialize;
use sokkel_settings::{Secret, Settings};

/// Settings with credentials in them.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    /// The key for the payments API.
    api_key: Secret<String>,
    /// A numeric PIN; masked although its type is not `Secret`.
    #[setting(secret)]
    pin: u16,
    /// The database.
    #[setting(nested)]
    database: Database,
}

/// How to reach the database.
#[derive(Debug, Deserialize, Settings)]
struct Database {
    /// Where the database is.
    #[setting(default = String::from("postgres://localhost/app"))]
    url: String,
    /// The database password.
    password: Option<Secret<String>>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A secrets directory as a container would mount it.
    let dir = scratch_dir("secrets")?;
    std::fs::write(dir.join("APP_API_KEY"), "pk_live_123\n")?;
    std::fs::write(dir.join("app_database__password"), "hunter2\n")?;

    let config = Config::builder()
        .env_vars([("APP_PIN", "4321")])
        .secrets_dir(&dir)
        .load()?;

    // Debug output masks every `Secret<T>`. `pin` is a plain u16: its
    // `#[setting(secret)]` masks it in listings and errors, not in Debug.
    println!("{config:#?}\n");
    // The value is there for the code that needs it.
    println!("api key has {} characters", config.api_key.expose().len());
    println!("pin has {} digits", config.pin.to_string().len());
    let password = config
        .database
        .password
        .as_ref()
        .map_or(0, |p| p.expose().len());
    println!(
        "{} with a password of {password} characters",
        config.database.url
    );

    // So does the listing.
    println!(
        "\n{}",
        Config::builder()
            .env_vars([("APP_PIN", "4321")])
            .secrets_dir(&dir)
            .explain()?
    );

    // And an error about a secret leaves the value out.
    let error = Config::builder()
        .env_vars([("APP_PIN", "open-sesame")])
        .secrets_dir(&dir)
        .load()
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    println!("{error}");

    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

fn scratch_dir(name: &str) -> std::io::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "sokkel-settings-example-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}
