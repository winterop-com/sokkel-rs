//! Listing every setting with its value and where it came from.

use std::fmt;

use crate::schema::{Leaf, Schema};
use crate::value::{Origin, Value, ValueKind, join_path};

/// Every setting with its value, its origin, its variables and its doc,
/// from [`Builder::explain`](crate::Builder::explain). Its `Display` is
/// for a `settings` command:
///
/// ```text
/// port = 9090
///   from environment variable APP_PORT
///   env APP_PORT
///   The port to listen on.
///
/// database.password = [redacted]
///   from secret file /run/secrets/APP_DATABASE__PASSWORD
///   env APP_DATABASE__PASSWORD
///
/// database.url is not set
///   env APP_DATABASE__URL, DATABASE_URL
///   Where the database is.
/// ```
///
/// After them come the keys that a file or a provider set and that no
/// setting reads, under `Keys no setting reads:`. They are often typing
/// errors. Variables are read by name only. Thus a misspelled variable is
/// not listed: it is never read.
///
/// ```
/// use sokkel_settings::{Origin, Settings, Value};
///
/// #[derive(serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     /// The port to listen on.
///     #[setting(default = 8080)]
///     port: u16,
///     /// Where the database is.
///     #[setting(env = "DATABASE_URL")]
///     database_url: Option<String>,
/// }
///
/// let origin = Origin::Custom { name: "app.toml".into() };
/// let mut file = Value::map(origin.clone());
/// file.insert("prot", Value::string("9000", origin)); // a typo
///
/// let listing = Config::builder().no_env().provider(file).explain()?;
/// assert_eq!(
///     listing.to_string(),
///     "\
/// port = 8080
///   from default
///   env APP_PORT
///   The port to listen on.
///
/// database_url is not set
///   env DATABASE_URL
///   Where the database is.
///
/// Keys no setting reads:
///   prot (app.toml)
/// "
/// );
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct Explanation {
    entries: Vec<Entry>,
    unknown: Vec<UnknownKey>,
}

/// One setting in an [`Explanation`]. It is for programs that show
/// settings in their own way, such as a JSON endpoint or a table.
///
/// ```
/// use sokkel_settings::{Origin, Secret, Settings};
///
/// #[derive(serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     /// The key for the payments API.
///     #[setting(alias = "PAYMENTS_KEY")]
///     api_key: Secret<String>,
/// }
///
/// let listing = Config::builder().env_vars([("PAYMENTS_KEY", "s3cr3t")]).explain()?;
/// let entry = listing.get("api_key").unwrap();
/// assert_eq!(entry.value.as_deref(), Some("[redacted]"));
/// assert_eq!(entry.origin, Some(Origin::Env { var: "PAYMENTS_KEY".into() }));
/// assert_eq!(entry.env, ["APP_API_KEY", "PAYMENTS_KEY"]);
/// assert_eq!(entry.doc, "The key for the payments API.");
/// assert_eq!(entry.ty, "Secret<String>");
/// assert!(entry.secret);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Entry {
    /// The dotted key.
    pub key: String,
    /// The value. It is as written for a variable, a `.env` entry or a
    /// secret file, and in TOML's inline syntax otherwise. It is
    /// `[redacted]` for a secret, and `None` when no source set it.
    pub value: Option<String>,
    /// Where the value came from.
    pub origin: Option<Origin>,
    /// The variables that set it. The first one that is set is used.
    pub env: Vec<String>,
    /// The field's doc comment.
    pub doc: &'static str,
    /// The Rust type, as written.
    pub ty: &'static str,
    /// Whether the value is masked.
    pub secret: bool,
}

/// A key that a source set and no setting reads. It is often a typing
/// error.
///
/// ```
/// use sokkel_settings::{Origin, Settings, Value};
///
/// # #[derive(serde::Deserialize, Settings)]
/// # struct Config { #[setting(default = 8080)] port: u16 }
/// let origin = Origin::Custom { name: "overrides".into() };
/// let mut layer = Value::map(origin.clone());
/// layer.insert("database.urll", Value::string("postgres://db", origin.clone()));
///
/// let listing = Config::builder().no_env().provider(layer).explain()?;
/// let unknown = &listing.unknown()[0];
/// assert_eq!(unknown.key, "database");
/// assert_eq!(unknown.origin, origin);
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct UnknownKey {
    /// The dotted key.
    pub key: String,
    /// Where it was set.
    pub origin: Origin,
}

impl Explanation {
    pub(crate) fn new(schema: &'static Schema, leaves: &[Leaf], tree: &Value) -> Self {
        let entries = leaves
            .iter()
            .map(|leaf| {
                let value = tree.get_path(&leaf.path);
                Entry {
                    key: leaf.key(),
                    value: value.map(|v| {
                        if leaf.secret {
                            "[redacted]".to_owned()
                        } else {
                            shown(v)
                        }
                    }),
                    origin: value.map(|v| v.origin().clone()),
                    env: leaf.env.clone(),
                    doc: leaf.field.doc(),
                    ty: leaf.field.ty(),
                    secret: leaf.secret,
                }
            })
            .collect();
        let mut unknown = Vec::new();
        unknown_keys(schema, tree, &mut Vec::new(), false, &mut unknown);
        Self { entries, unknown }
    }

    /// The settings, in declaration order. The settings of a nested struct
    /// are in its place.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// struct Config {
    ///     #[setting(nested)]
    ///     database: Database,
    ///     #[setting(default = 8080)]
    ///     port: u16,
    /// }
    ///
    /// #[derive(serde::Deserialize, Settings)]
    /// struct Database {
    ///     #[setting(default = 5)]
    ///     pool: u32,
    /// }
    ///
    /// let listing = Config::builder().no_env().explain()?;
    /// let keys: Vec<&str> = listing.entries().iter().map(|e| e.key.as_str()).collect();
    /// assert_eq!(keys, ["database.pool", "port"]);
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The setting with this dotted key.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// # #[derive(serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let listing = Config::builder().env_vars([("APP_PORT", "9000")]).explain()?;
    /// assert_eq!(listing.get("port").unwrap().value.as_deref(), Some("9000"));
    /// assert!(listing.get("host").is_none());
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.key == key)
    }

    /// Keys that a source set and no setting reads. See [`UnknownKey`].
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// # #[derive(serde::Deserialize, Settings)]
    /// # struct Config { #[setting(default = 8080)] port: u16 }
    /// let listing = Config::builder().no_env().explain()?;
    /// assert!(listing.unknown().is_empty());
    /// # Ok::<(), sokkel_settings::Error>(())
    /// ```
    pub fn unknown(&self) -> &[UnknownKey] {
        &self.unknown
    }
}

/// A value as a reader would write it: text from a variable or a secret
/// file as it was given, anything else in TOML's inline syntax.
fn shown(value: &Value) -> String {
    match (value.kind(), value.origin()) {
        (
            ValueKind::String(text),
            Origin::Env { .. } | Origin::DotEnv { .. } | Origin::SecretFile { .. },
        ) => text.clone(),
        _ => value.to_string(),
    }
}

fn unknown_keys(
    schema: &Schema,
    node: &Value,
    path: &mut Vec<String>,
    secret: bool,
    out: &mut Vec<UnknownKey>,
) {
    let ValueKind::Map(map) = node.kind() else {
        return;
    };
    for (key, value) in map {
        if let Some(field) = schema.fields().iter().find(|f| f.name() == key) {
            if let Some(nested) = field.nested() {
                path.push(key.clone());
                unknown_keys(nested, value, path, secret || field.is_secret(), out);
                path.pop();
            }
        } else {
            // Inside a secret struct even a key's name may be data.
            let key = if secret {
                format!("{}.[redacted]", join_path(path))
            } else {
                path.push(key.clone());
                let joined = join_path(path);
                path.pop();
                joined
            };
            out.push(UnknownKey {
                key,
                origin: value.origin().clone(),
            });
        }
    }
}

impl fmt::Display for Explanation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, entry) in self.entries.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            match &entry.value {
                Some(value) => writeln!(f, "{} = {value}", entry.key)?,
                None => writeln!(f, "{} is not set", entry.key)?,
            }
            if let Some(origin) = &entry.origin {
                writeln!(f, "  from {origin}")?;
            }
            if !entry.env.is_empty() {
                writeln!(f, "  env {}", entry.env.join(", "))?;
            }
            for line in entry.doc.lines() {
                writeln!(f, "  {line}")?;
            }
        }
        if !self.unknown.is_empty() {
            f.write_str("\nKeys no setting reads:\n")?;
            for key in &self.unknown {
                writeln!(f, "  {} ({})", key.key, key.origin)?;
            }
        }
        Ok(())
    }
}
