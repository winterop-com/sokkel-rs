//! Validation: rules across settings, checked once every value has its
//! type, and reported with where each value came from.
//!
//! ```sh
//! cargo run --example validation
//! ```

use serde::Deserialize;
use sokkel_settings::{Settings, Violations};

/// Settings for a server with optional TLS.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_", validate = Config::check)]
struct Config {
    /// The port to listen on.
    #[setting(default = 8443)]
    port: u16,
    /// How many worker threads to run.
    #[setting(default = 4)]
    workers: u8,
    /// TLS, when both files are set.
    #[setting(nested)]
    tls: Tls,
}

impl Config {
    fn check(&self) -> Result<(), Violations> {
        let mut v = Violations::new();
        v.check(self.port >= 1024, "port", "must be 1024 or above");
        v.check(
            (1..=64).contains(&self.workers),
            "workers",
            "must be between 1 and 64",
        );
        v.into_result()
    }
}

/// The certificate and key, set together or not at all.
#[derive(Debug, Deserialize, Settings)]
#[settings(validate = Tls::check)]
struct Tls {
    /// The certificate file.
    cert: Option<String>,
    /// The private key file.
    key: Option<String>,
}

impl Tls {
    fn check(&self) -> Result<(), Violations> {
        let mut v = Violations::new();
        if self.cert.is_some() != self.key.is_some() {
            // The key is relative to this struct; the loader puts it under `tls`.
            v.add("key", "must be set together with tls.cert");
        }
        v.into_result()
    }
}

fn main() {
    let good =
        Config::builder().env_vars([("APP_TLS__CERT", "cert.pem"), ("APP_TLS__KEY", "key.pem")]);
    match good.load() {
        Ok(config) => println!("valid:\n{config:#?}\n"),
        Err(error) => println!("{error}\n"),
    }

    let bad = Config::builder().env_vars([
        ("APP_PORT", "80"),
        ("APP_WORKERS", "0"),
        ("APP_TLS__CERT", "cert.pem"),
    ]);
    match bad.load() {
        Ok(config) => println!("valid:\n{config:#?}"),
        // Three problems, all reported, each with its variable.
        Err(error) => println!("{error}"),
    }
}
