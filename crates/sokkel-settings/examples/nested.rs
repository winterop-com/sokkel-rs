//! Nested settings: a struct inside the settings, a table in a file, and a
//! key prefix joined by `__` in variable names.
//!
//! ```sh
//! cargo run --example nested
//! APP_DATABASE__POOL__SIZE=50 cargo run --example nested
//! ```

use serde::Deserialize;
use sokkel_settings::{Schema, Settings};

/// Settings for a service with a database.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    /// The port to listen on.
    #[setting(default = 8080)]
    port: u16,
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
    /// The connection pool.
    #[setting(nested)]
    pool: Pool,
}

/// The connection pool.
#[derive(Debug, Deserialize, Settings)]
struct Pool {
    /// How many connections to keep.
    #[setting(default = 5)]
    size: u32,
    /// How long to wait for a free connection.
    #[setting(default = 30)]
    timeout_seconds: u64,
}

/// Prints each setting's variable, walking the schema the derive generated.
fn print_variables(schema: &Schema, prefix: &str, delimiter: &str) {
    for field in schema.fields() {
        let name = format!("{prefix}{}", field.name().to_uppercase());
        match field.nested() {
            Some(nested) => print_variables(nested, &format!("{name}{delimiter}"), delimiter),
            None => println!("  {name:<32} {}", field.doc()),
        }
    }
}

fn main() -> Result<(), sokkel_settings::Error> {
    let schema = Config::schema();
    println!("Variables read:");
    print_variables(schema, schema.env_prefix(), schema.nested_delimiter());

    let config = Config::load()?;
    let pool = &config.database.pool;
    println!(
        "\nport {}, database {}, pool of {} with a {} s timeout",
        config.port, config.database.url, pool.size, pool.timeout_seconds
    );
    Ok(())
}
