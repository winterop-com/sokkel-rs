//! A custom source: here, flags from the command line, ranked above every
//! other source; and a second one placed in the middle of the order.
//!
//! ```sh
//! cargo run --example provider
//! cargo run --example provider -- --port 3000
//! APP_PORT=9000 cargo run --example provider -- --port 3000
//! ```

use serde::Deserialize;
use sokkel_settings::{Origin, Provider, Settings, Source, Value};

/// Settings for a service.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    /// The port to listen on.
    #[setting(default = 8080)]
    port: u16,
    /// The region to serve.
    #[setting(default = String::from("local"))]
    region: String,
}

/// `--key value` pairs from the command line, as settings.
struct Flags(Vec<(String, String)>);

impl Flags {
    fn from_args() -> Self {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let pairs = args
            .chunks(2)
            .filter_map(|pair| match pair {
                [key, value] => key
                    .strip_prefix("--")
                    .map(|k| (k.replace('-', "_"), value.clone())),
                _ => None,
            })
            .collect();
        Self(pairs)
    }
}

impl Provider for Flags {
    fn name(&self) -> String {
        "command line".into()
    }

    fn provide(&self) -> Result<Value, String> {
        let mut root = Value::map(Origin::Custom { name: self.name() });
        for (key, value) in &self.0 {
            // Each value says which flag set it; text converts to the
            // field's type as a variable would.
            let origin = Origin::Custom {
                name: format!("--{}", key.replace('_', "-")),
            };
            root.insert(key, Value::string(value.clone(), origin));
        }
        Ok(root)
    }
}

/// Site-wide defaults, as a fixed layer: above the code's defaults, below
/// everything else.
fn site_defaults() -> Value {
    let origin = Origin::Custom {
        name: "site defaults".into(),
    };
    let mut root = Value::map(origin.clone());
    root.insert("region", Value::string("eu-north", origin));
    root
}

fn main() -> Result<(), sokkel_settings::Error> {
    let mut order = Source::default_order();
    order.insert(1, Source::provider(site_defaults()));

    let builder = Config::builder()
        .sources(order)
        .provider(Flags::from_args());
    let config = builder.load()?;
    println!("serving {} on port {}\n", config.region, config.port);
    print!("{}", builder.explain()?);
    Ok(())
}
