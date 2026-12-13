//! What the derive reads from a struct: variable names and aliases,
//! nesting, serde's attributes, defaults.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use sokkel_settings::{Settings, Source};

#[cfg(any(feature = "toml", feature = "yaml"))]
mod common;
#[cfg(any(feature = "toml", feature = "yaml"))]
use common::TempDir;
use serde::Deserialize;

const NONE: [(&str, &str); 0] = [];

#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    #[setting(nested)]
    database: Database,
    #[setting(nested)]
    http: Http,
}

#[derive(Debug, Deserialize, Settings)]
struct Database {
    #[setting(env = "DATABASE_URL", alias = "PG_URL", alias = "DB_URL")]
    url: String,
    #[setting(default = 5)]
    pool: u32,
}

#[derive(Debug, Deserialize, Settings)]
struct Http {
    #[setting(default = 8080)]
    port: u16,
    #[setting(nested)]
    tls: Tls,
}

#[derive(Debug, Deserialize, Settings)]
struct Tls {
    #[setting(default)]
    enabled: bool,
}

#[test]
fn nested_keys_take_the_delimiter() {
    let config = Config::builder()
        .env_vars([
            ("DATABASE_URL", "pg://a"),
            ("APP_DATABASE__POOL", "9"),
            ("APP_HTTP__PORT", "81"),
            ("APP_HTTP__TLS__ENABLED", "on"),
        ])
        .load()
        .unwrap();
    assert_eq!(config.database.url, "pg://a");
    assert_eq!(config.database.pool, 9);
    assert_eq!(config.http.port, 81);
    assert!(config.http.tls.enabled);
}

#[test]
fn an_explicit_name_replaces_the_derived_one() {
    let error = Config::builder()
        .env_vars([("APP_DATABASE__URL", "pg://ignored")])
        .load()
        .unwrap_err();
    assert!(
        error.to_string().contains("database.url: missing"),
        "{error}"
    );
}

#[test]
fn aliases_keep_old_names_working() {
    let config = Config::builder()
        .env_vars([("DB_URL", "pg://old")])
        .load()
        .unwrap();
    assert_eq!(config.database.url, "pg://old");
}

#[test]
fn the_first_name_set_wins() {
    let config = Config::builder()
        .env_vars([("DB_URL", "pg://older"), ("PG_URL", "pg://old")])
        .load()
        .unwrap();
    assert_eq!(config.database.url, "pg://old");
    let config = Config::builder()
        .env_vars([("DATABASE_URL", "pg://new"), ("PG_URL", "pg://old")])
        .load()
        .unwrap();
    assert_eq!(config.database.url, "pg://new");
}

#[test]
fn the_builder_can_change_the_prefix_and_delimiter() {
    let config = Config::builder()
        .env_prefix("SVC_")
        .nested_delimiter("_")
        .env_vars([("DATABASE_URL", "pg://a"), ("SVC_HTTP_TLS_ENABLED", "1")])
        .load()
        .unwrap();
    assert!(config.http.tls.enabled);
}

#[test]
fn nested_structs_come_from_file_tables() {
    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    struct Only {
        #[setting(nested)]
        http: Http,
    }
    let origin = sokkel_settings::Origin::Custom {
        name: "test".into(),
    };
    let mut layer = sokkel_settings::Value::map(origin.clone());
    layer.insert(
        "http.tls.enabled",
        sokkel_settings::Value::string("true", origin),
    );
    let only = Only::builder()
        .env_vars(NONE)
        .provider(layer)
        .load()
        .unwrap();
    assert!(only.http.tls.enabled);
    assert_eq!(only.http.port, 8080);
}

#[derive(Debug, Deserialize, Settings)]
#[serde(rename_all = "camelCase")]
#[settings(env_prefix = "X_", nested_delimiter = "-")]
struct Renamed {
    #[setting(default = 1)]
    pool_size: u8,
    #[serde(rename = "LISTEN")]
    #[setting(default = String::from("::"))]
    listen_address: String,
    #[serde(default)]
    retries: u8,
    #[serde(skip)]
    cache: Vec<u8>,
}

#[test]
fn serde_renames_shape_keys_and_variables() {
    let schema = Renamed::schema();
    let names: Vec<&str> = schema.fields().iter().map(|f| f.name()).collect();
    assert_eq!(names, ["poolSize", "LISTEN", "retries"]);
    let renamed = Renamed::builder()
        .env_vars([("X_POOLSIZE", "3"), ("X_LISTEN", "0.0.0.0")])
        .load()
        .unwrap();
    assert_eq!(renamed.pool_size, 3);
    assert_eq!(renamed.listen_address, "0.0.0.0");
    assert_eq!(renamed.retries, 0);
    assert!(renamed.cache.is_empty());
}

#[test]
fn collections_read_from_one_variable() {
    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    struct Lists {
        hosts: Vec<String>,
        weights: BTreeMap<String, u8>,
        #[setting(default = vec![1, 2])]
        ports: Vec<u16>,
    }
    let lists = Lists::builder()
        .env_vars([
            ("APP_HOSTS", "a.example, b.example"),
            ("APP_WEIGHTS", "{ a = 1, b = 2 }"),
        ])
        .load()
        .unwrap();
    assert_eq!(lists.hosts, ["a.example", "b.example"]);
    assert_eq!(lists.weights["b"], 2);
    assert_eq!(lists.ports, [1, 2]);
}

#[test]
fn enums_read_from_variables() {
    #[derive(Debug, Deserialize, PartialEq, serde::Serialize)]
    #[serde(rename_all = "lowercase")]
    enum Level {
        Info,
        Debug,
    }
    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    struct Logging {
        #[setting(default = Level::Info)]
        level: Level,
    }
    let logging = Logging::builder()
        .env_vars([("APP_LEVEL", "debug")])
        .load()
        .unwrap();
    assert_eq!(logging.level, Level::Debug);
    let logging = Logging::builder().env_vars(NONE).load().unwrap();
    assert_eq!(logging.level, Level::Info);
}

#[test]
fn optional_fields_may_stay_unset() {
    #[derive(Debug, Deserialize, Settings)]
    struct Maybe {
        name: Option<String>,
    }
    let maybe = Maybe::builder()
        .env_vars(NONE)
        .sources([Source::Defaults, Source::Env])
        .load()
        .unwrap();
    assert_eq!(maybe.name, None);
}

#[test]
fn the_schema_carries_docs_and_types() {
    /// Top-level doc.
    #[derive(Debug, Deserialize, Settings)]
    struct Documented {
        /// First line.
        ///
        /// Third line.
        #[setting(default = 1)]
        count: u8,
        secret: sokkel_settings::Secret<String>,
        #[setting(secret)]
        token: String,
    }
    let schema = Documented::schema();
    assert_eq!(schema.doc(), "Top-level doc.");
    let count = &schema.fields()[0];
    assert_eq!(count.doc(), "First line.\n\nThird line.");
    assert_eq!(count.ty(), "u8");
    assert!(schema.fields()[1].is_secret());
    assert_eq!(schema.fields()[1].ty(), "sokkel_settings::Secret<String>");
    assert!(schema.fields()[2].is_secret());
}

#[test]
fn a_nested_struct_of_optional_fields_needs_no_source() {
    #[derive(Debug, Deserialize, Settings)]
    struct Inner {
        name: Option<String>,
        #[serde(default)]
        count: u8,
    }
    #[derive(Debug, Deserialize, Settings)]
    struct Outer {
        #[setting(nested)]
        inner: Inner,
    }
    let outer = Outer::builder().env_vars(NONE).load().unwrap();
    assert_eq!(outer.inner.name, None);
    assert_eq!(outer.inner.count, 0);
}

#[test]
fn a_nested_field_keeps_its_serde_default() {
    #[derive(Debug, Deserialize, Settings)]
    struct Db {
        host: String,
    }
    fn local() -> Db {
        Db {
            host: "localhost".into(),
        }
    }
    #[derive(Debug, Deserialize, Settings)]
    struct Outer {
        #[setting(nested)]
        #[serde(default = "local")]
        db: Db,
    }
    let outer = Outer::builder().env_vars(NONE).load().unwrap();
    assert_eq!(outer.db.host, "localhost");
}

#[test]
fn a_higher_source_replaces_a_setting_whole() {
    #[derive(Debug, Deserialize, PartialEq, serde::Serialize)]
    enum Mode {
        Custom(u8),
        Range(u8, u8),
    }
    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    struct Modes {
        #[setting(default = Mode::Custom(3))]
        mode: Mode,
        #[setting(default = BTreeMap::from([("a".to_owned(), 1)]))]
        weights: BTreeMap<String, u8>,
    }
    let origin = sokkel_settings::Origin::Custom {
        name: "file".into(),
    };
    let mut layer = sokkel_settings::Value::map(origin.clone());
    layer.insert(
        "mode.Range",
        sokkel_settings::Value::string("[1, 2]", origin.clone()),
    );
    layer.insert("weights.b", sokkel_settings::Value::string("2", origin));
    let modes = Modes::builder()
        .env_vars(NONE)
        .provider(layer)
        .load()
        .unwrap();
    assert_eq!(modes.mode, Mode::Range(1, 2));
    assert_eq!(modes.weights, BTreeMap::from([("b".to_owned(), 2)]));
}

mod defaulted {
    use super::*;

    #[derive(Debug, Deserialize, Settings)]
    pub struct Db {
        pub host: String,
        #[setting(default = 5)]
        pub pool: u8,
    }

    pub fn local() -> Db {
        Db {
            host: "localhost".into(),
            pool: 9,
        }
    }

    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    pub struct Outer {
        #[setting(nested)]
        #[serde(default = "local")]
        pub db: Db,
        #[setting(default = Self::port())]
        pub port: u16,
    }

    impl Outer {
        fn port() -> u16 {
            8080
        }
    }
}

#[test]
fn a_nested_serde_default_wins_over_its_fields_defaults() {
    let outer = defaulted::Outer::builder().env_vars(NONE).load().unwrap();
    assert_eq!((outer.db.host.as_str(), outer.db.pool), ("localhost", 9));
    assert_eq!(outer.port, 8080);

    let outer = defaulted::Outer::builder()
        .env_vars([("APP_DB__HOST", "db.internal")])
        .load()
        .unwrap();
    assert_eq!((outer.db.host.as_str(), outer.db.pool), ("db.internal", 5));
}

#[test]
fn a_bad_value_elsewhere_does_not_blame_an_absent_defaulted_struct() {
    let error = defaulted::Outer::builder()
        .env_vars([("APP_PORT", "x")])
        .load()
        .unwrap_err();
    let keys: Vec<&str> = error
        .problems()
        .iter()
        .filter_map(sokkel_settings::Problem::key)
        .collect();
    assert_eq!(keys, ["port"], "{error}");
}

#[cfg(feature = "toml")]
#[test]
fn a_template_keeps_a_defaulted_struct_commented_out() {
    let template = defaulted::Outer::template();
    assert!(template.contains("\n#[db]\n"), "{template}");
    let dir = TempDir::new();
    let file = dir.write("app.toml", &template);
    let outer = defaulted::Outer::builder()
        .env_vars(NONE)
        .file(file)
        .load()
        .unwrap();
    assert_eq!(outer.db.host, "localhost");
}

mod pooled {
    use super::*;

    #[derive(Debug, Deserialize, Settings)]
    pub struct Pool {
        #[setting(default = 5)]
        pub size: u8,
    }

    pub fn fallback() -> Pool {
        Pool { size: 9 }
    }

    #[derive(Debug, Deserialize, Settings)]
    pub struct Outer {
        #[setting(nested)]
        #[serde(default = "fallback")]
        pub pool: Pool,
    }
}

#[test]
fn an_empty_table_a_source_wrote_counts_as_set() {
    let absent = pooled::Outer::builder().env_vars(NONE).load().unwrap();
    assert_eq!(absent.pool.size, 9);

    let origin = sokkel_settings::Origin::Custom {
        name: "file".into(),
    };
    let mut layer = sokkel_settings::Value::map(origin.clone());
    layer.insert("pool", sokkel_settings::Value::map(origin));
    let empty = pooled::Outer::builder()
        .env_vars(NONE)
        .provider(layer)
        .load()
        .unwrap();
    assert_eq!(empty.pool.size, 5);
}

#[cfg(feature = "yaml")]
#[test]
fn an_empty_yaml_section_keeps_the_defaults_inside_it() {
    // YAML reads `pool:` with nothing under it as null: an empty table, set
    // like `[pool]` in TOML, not a value that wipes out the nested defaults.
    let dir = TempDir::new();
    let file = dir.write("app.yaml", "pool:\n  #size: 7\n");
    let outer = pooled::Outer::builder()
        .env_vars(NONE)
        .file(file)
        .load()
        .unwrap();
    assert_eq!(outer.pool.size, 5);

    // Nested in another section, the same: `db:` and `pool:` are set, as
    // `[db.pool]` would be, so serde's defaults for them do not apply.
    let file = dir.write("deep.yaml", "db:\n  pool:\n");
    let outer = deep::Outer::builder()
        .env_vars(NONE)
        .file(file)
        .load()
        .unwrap();
    assert_eq!(outer.db.pool.size, None);
}

mod deep {
    use super::*;

    #[derive(Debug, Deserialize, Settings)]
    pub struct Pool {
        pub size: Option<u8>,
    }

    #[derive(Debug, Default, Deserialize, Settings)]
    pub struct Db {
        pub host: Option<String>,
        #[setting(nested)]
        pub pool: Pool,
    }

    impl Default for Pool {
        fn default() -> Self {
            Self { size: Some(3) }
        }
    }

    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    pub struct Outer {
        #[setting(nested)]
        #[serde(default)]
        pub db: Db,
    }
}

#[test]
fn a_defaulted_struct_set_by_a_source_gets_its_nested_tables() {
    let absent = deep::Outer::builder().env_vars(NONE).load().unwrap();
    assert_eq!(absent.db.pool.size, Some(3));
    let set = deep::Outer::builder()
        .env_vars([("APP_DB__HOST", "localhost")])
        .load()
        .unwrap();
    assert_eq!(set.db.host.as_deref(), Some("localhost"));
    assert_eq!(set.db.pool.size, None);
}

#[test]
fn field_renames_match_serde() {
    #[derive(Debug, Deserialize, Settings)]
    #[serde(rename_all = "lowercase")]
    #[allow(non_snake_case)]
    struct Mixed {
        myURL: String,
    }
    let mixed = Mixed::builder()
        .env_vars([("MYURL", "localhost")])
        .load()
        .unwrap();
    assert_eq!(mixed.myURL, "localhost");
}

#[test]
fn reads_a_128_bit_integer_from_the_environment() {
    #[derive(Debug, Deserialize, Settings)]
    #[settings(env_prefix = "APP_")]
    struct Wide {
        value: i128,
    }
    let wide = Wide::builder()
        .env_vars([("APP_VALUE", "18446744073709551616")])
        .load()
        .unwrap();
    assert_eq!(wide.value, 18_446_744_073_709_551_616);
}

#[test]
fn a_128_bit_field_takes_a_default() {
    #[derive(Debug, Deserialize, Settings)]
    struct Counts {
        #[setting(default)]
        count: u128,
        #[setting(default = -5)]
        offset: i128,
    }
    let counts = Counts::builder().env_vars(NONE).load().unwrap();
    assert_eq!((counts.count, counts.offset), (0, -5));
}
