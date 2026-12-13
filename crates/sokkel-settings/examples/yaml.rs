//! A YAML config file, with errors that point at its lines.
//!
//! ```sh
//! cargo run --example yaml
//! ```

use std::path::PathBuf;

use serde::Deserialize;
use sokkel_settings::Settings;

/// Settings for a proxy.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "PROXY_")]
struct Config {
    /// The address to listen on.
    #[setting(default = String::from("0.0.0.0:8080"))]
    listen: String,
    /// Where requests go.
    upstreams: Vec<Upstream>,
}

/// One upstream server.
#[derive(Debug, Deserialize)]
struct Upstream {
    host: String,
    #[serde(default = "one")]
    weight: u8,
}

fn one() -> u8 {
    1
}

const GOOD: &str = "\
listen: 127.0.0.1:9000
upstreams:
  - host: a.internal
    weight: 3
  - host: b.internal
";

const BAD: &str = "\
listen: 127.0.0.1:9000
upstreams:
  - host: a.internal
    weight: heavy
";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!(
        "sokkel-settings-example-yaml-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir)?;
    let path: PathBuf = dir.join("proxy.yaml");

    std::fs::write(&path, GOOD)?;
    let config = Config::builder().no_env().file(&path).load()?;
    println!("listening on {}", config.listen);
    for upstream in &config.upstreams {
        println!("  -> {} (weight {})", upstream.host, upstream.weight);
    }
    println!();

    // The error names the key, with its list index, and the file's line.
    std::fs::write(&path, BAD)?;
    if let Err(error) = Config::builder().no_env().file(&path).load() {
        println!("{error}");
    }

    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
