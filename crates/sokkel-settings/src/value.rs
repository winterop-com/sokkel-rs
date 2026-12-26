//! The value tree: what every source is turned into before the layers merge.
//!
//! A [`Value`] is a scalar, a list or a map, and every node carries the
//! [`Origin`] it came from: a default, a file and line, an environment
//! variable, a `.env` entry, a secret file or a custom provider. Merging
//! layers keeps the origin of whichever layer supplied each leaf, so a
//! loaded setting can always say where it came from.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::path::PathBuf;

use serde::Serialize;

/// Where a value came from.
///
/// It is shown in error messages and in the [`Explanation`](crate::Explanation)
/// listing.
///
/// ```
/// use sokkel_settings::Origin;
///
/// let origin = Origin::Env { var: "APP_PORT".into() };
/// assert_eq!(origin.to_string(), "environment variable APP_PORT");
/// ```
///
/// The text of each kind:
///
/// ```
/// use sokkel_settings::Origin;
/// use std::path::PathBuf;
///
/// let shown = [
///     Origin::Default,
///     Origin::File { path: PathBuf::from("app.toml"), line: Some(7) },
///     Origin::Env { var: "APP_PORT".into() },
///     Origin::DotEnv { path: Some(PathBuf::from(".env")), var: "APP_PORT".into(), line: 3 },
///     Origin::DotEnv { path: None, var: "APP_PORT".into(), line: 1 },
///     Origin::SecretFile { path: PathBuf::from("/run/secrets/app_api_key") },
///     Origin::Custom { name: "vault".into() },
/// ]
/// .map(|origin| origin.to_string());
///
/// assert_eq!(
///     shown,
///     [
///         "default",
///         "app.toml, line 7",
///         "environment variable APP_PORT",
///         "APP_PORT in .env, line 3",
///         "APP_PORT in .env contents, line 1",
///         "secret file /run/secrets/app_api_key",
///         "vault",
///     ]
/// );
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Origin {
    /// The default declared on the field.
    Default,
    /// A config file.
    File {
        /// The file's path, as it was given.
        path: PathBuf,
        /// The 1-based line of the key, when the parser reports it.
        line: Option<usize>,
    },
    /// A variable of the process environment (or of the map given
    /// instead).
    Env {
        /// The variable's name.
        var: String,
    },
    /// An entry of a `.env` file.
    DotEnv {
        /// The file's path, or `None` for contents given as a string.
        path: Option<PathBuf>,
        /// The variable's name.
        var: String,
        /// The 1-based line of the entry.
        line: usize,
    },
    /// A file in the secrets directory.
    SecretFile {
        /// The file's path.
        path: PathBuf,
    },
    /// A provider added with
    /// [`Builder::provider`](crate::Builder::provider), or a value built
    /// in code.
    Custom {
        /// The name that the provider gave.
        name: String,
    },
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Origin::Default => f.write_str("default"),
            Origin::File {
                path,
                line: Some(line),
            } => write!(f, "{}, line {line}", path.display()),
            Origin::File { path, line: None } => write!(f, "{}", path.display()),
            Origin::Env { var } => write!(f, "environment variable {var}"),
            Origin::DotEnv {
                path: Some(path),
                var,
                line,
            } => write!(f, "{var} in {}, line {line}", path.display()),
            Origin::DotEnv {
                path: None,
                var,
                line,
            } => write!(f, "{var} in .env contents, line {line}"),
            Origin::SecretFile { path } => write!(f, "secret file {}", path.display()),
            Origin::Custom { name } => f.write_str(name),
        }
    }
}

/// A map of keys to values, sorted by key: the content of a map
/// [`Value`].
///
/// ```
/// use sokkel_settings::{Map, Origin, Value, ValueKind};
///
/// let mut map = Map::new();
/// map.insert("port".into(), Value::string("9000", Origin::Default));
/// let root = Value::new(ValueKind::Map(map), Origin::Default);
/// assert_eq!(root.as_map().unwrap().len(), 1);
/// ```
pub type Map = BTreeMap<String, Value>;

/// The content of a [`Value`].
///
/// ```
/// use sokkel_settings::{Origin, Value, ValueKind};
///
/// let file = Origin::Custom { name: "app.toml".into() };
/// let port = Value::from_serialize(&9000, &file).unwrap();
/// assert_eq!(port.kind(), &ValueKind::Int(9000)); // typed, as a file gives it
///
/// let env = Origin::Env { var: "APP_PORT".into() };
/// let port = Value::string("9000", env);
/// assert_eq!(port.kind(), &ValueKind::String("9000".into())); // text, as a variable gives it
/// ```
#[derive(Debug, Clone, PartialEq)]
pub enum ValueKind {
    /// No value: YAML's `null` or `~`, or `None` from a default.
    Null,
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A floating-point number.
    Float(f64),
    /// A string. Environment variables, `.env` entries and secret files
    /// are always strings. They convert to the type of the field when the
    /// settings are deserialized.
    String(String),
    /// A list.
    List(Vec<Value>),
    /// A map from keys to values.
    Map(Map),
}

/// A node of the value tree, with the [`Origin`] that it came from.
///
/// You need it only to write a custom [`Provider`](crate::Provider), or to
/// inspect the merged layers with
/// [`Builder::layers`](crate::Builder::layers).
///
/// ```
/// use sokkel_settings::{Origin, Value};
///
/// let origin = Origin::Custom { name: "vault".into() };
/// let mut root = Value::map(origin.clone());
/// root.insert("database.password", Value::string("hunter2", origin));
/// assert_eq!(
///     root.get("database.password").and_then(Value::as_str),
///     Some("hunter2")
/// );
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Value {
    kind: ValueKind,
    origin: Origin,
}

impl Value {
    /// A value of the given kind and origin.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value, ValueKind};
    ///
    /// let flag = Value::new(ValueKind::Bool(true), Origin::Default);
    /// assert_eq!(flag.to_string(), "true");
    /// ```
    pub fn new(kind: ValueKind, origin: Origin) -> Self {
        Self { kind, origin }
    }

    /// An empty map, to use as the root of a provider's layer.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value};
    ///
    /// let root = Value::map(Origin::Custom { name: "vault".into() });
    /// assert!(root.as_map().unwrap().is_empty());
    /// assert_eq!(root.to_string(), "{}");
    /// ```
    pub fn map(origin: Origin) -> Self {
        Self::new(ValueKind::Map(Map::new()), origin)
    }

    /// A string. Text converts to the type of the field when the settings
    /// load, as environment variables do. `"9000"` fills a `u16`, `"yes"`
    /// a `bool`, and `"a, b"` a `Vec<String>`.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value};
    ///
    /// let value = Value::string("9000", Origin::Default);
    /// assert_eq!(value.as_str(), Some("9000"));
    /// ```
    pub fn string(value: impl Into<String>, origin: Origin) -> Self {
        Self::new(ValueKind::String(value.into()), origin)
    }

    /// Converts anything that serde can serialize into a value tree. Every
    /// node has the given origin.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value};
    ///
    /// let value = Value::from_serialize(&[1, 2, 3], &Origin::Default).unwrap();
    /// assert_eq!(value.to_string(), "[1, 2, 3]");
    /// ```
    pub fn from_serialize<T: Serialize + ?Sized>(
        value: &T,
        origin: &Origin,
    ) -> Result<Self, crate::ser::SerializeError> {
        value.serialize(crate::ser::ValueSerializer::new(origin))
    }

    /// The content.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value, ValueKind};
    ///
    /// let value = Value::from_serialize(&1.5, &Origin::Default).unwrap();
    /// assert!(matches!(value.kind(), ValueKind::Float(x) if *x == 1.5));
    /// ```
    pub fn kind(&self) -> &ValueKind {
        &self.kind
    }

    /// Where it came from.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value};
    ///
    /// let value = Value::string("9000", Origin::Env { var: "APP_PORT".into() });
    /// assert_eq!(value.origin().to_string(), "environment variable APP_PORT");
    /// ```
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// The string, if this is a string.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value};
    ///
    /// assert_eq!(Value::string("on", Origin::Default).as_str(), Some("on"));
    /// assert_eq!(Value::map(Origin::Default).as_str(), None);
    /// ```
    pub fn as_str(&self) -> Option<&str> {
        match &self.kind {
            ValueKind::String(s) => Some(s),
            _ => None,
        }
    }

    /// The map, if this is a map.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value};
    ///
    /// let mut root = Value::map(Origin::Default);
    /// root.insert("database.url", Value::string("postgres://db", Origin::Default));
    /// let keys: Vec<&String> = root.as_map().unwrap().keys().collect();
    /// assert_eq!(keys, ["database"]);
    /// ```
    pub fn as_map(&self) -> Option<&Map> {
        match &self.kind {
            ValueKind::Map(map) => Some(map),
            _ => None,
        }
    }

    /// The value at a dotted key path, such as `database.url`.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value};
    ///
    /// let mut root = Value::map(Origin::Default);
    /// root.insert("database.url", Value::string("postgres://db", Origin::Default));
    /// assert_eq!(root.get("database.url").unwrap().as_str(), Some("postgres://db"));
    /// assert!(root.get("database.pool").is_none());
    /// ```
    pub fn get(&self, key: &str) -> Option<&Value> {
        let path: Vec<&str> = key.split('.').filter(|s| !s.is_empty()).collect();
        self.get_path(&path)
    }

    /// The value at a key path.
    pub(crate) fn get_path<S: AsRef<str>>(&self, path: &[S]) -> Option<&Value> {
        let mut node = self;
        for key in path {
            node = node.as_map()?.get(key.as_ref())?;
        }
        Some(node)
    }

    /// Takes the value at a key path out of the tree.
    pub(crate) fn remove_path<S: AsRef<str>>(&mut self, path: &[S]) {
        let Some((last, parents)) = path.split_last() else {
            return;
        };
        let mut node = self;
        for key in parents {
            let ValueKind::Map(map) = &mut node.kind else {
                return;
            };
            let Some(next) = map.get_mut(key.as_ref()) else {
                return;
            };
            node = next;
        }
        if let ValueKind::Map(map) = &mut node.kind {
            map.remove(last.as_ref());
        }
    }

    /// Whether this value and everything in it are defaults: no source
    /// set a value or wrote a table, even an empty one.
    pub(crate) fn only_defaults(&self) -> bool {
        self.origin == Origin::Default
            && match &self.kind {
                ValueKind::Map(map) => map.values().all(Value::only_defaults),
                _ => true,
            }
    }

    /// Puts a value at a dotted key path, such as `database.url`, and
    /// makes the maps that the path needs. If there is a value already,
    /// the two are merged. The new one overrides the old one.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value};
    ///
    /// let mut root = Value::map(Origin::Default);
    /// root.insert("database.url", Value::string("postgres://db", Origin::Default));
    /// root.insert("database.pool", Value::from_serialize(&5, &Origin::Default).unwrap());
    /// assert_eq!(root.to_string(), r#"{ database = { pool = 5, url = "postgres://db" } }"#);
    /// ```
    pub fn insert(&mut self, key: &str, value: Value) {
        let path: Vec<&str> = key.split('.').filter(|s| !s.is_empty()).collect();
        self.insert_path(&path, value);
    }

    /// Puts a value at a key path, creating the maps on the way.
    pub(crate) fn insert_path<S: AsRef<str>>(&mut self, path: &[S], value: Value) {
        let Some((first, rest)) = path.split_first() else {
            self.merge(value);
            return;
        };
        if !matches!(self.kind, ValueKind::Map(_)) {
            self.kind = ValueKind::Map(Map::new());
        }
        if let ValueKind::Map(map) = &mut self.kind {
            let origin = value.origin.clone();
            map.entry(first.as_ref().to_owned())
                .or_insert_with(|| Value::map(origin))
                .insert_path(rest, value);
        }
    }

    /// Merges `upper` over this value. Maps merge key by key. Anything
    /// else in `upper` replaces what was here, with its origin. A list
    /// replaces the whole list, and is not added to it.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Value};
    ///
    /// let mut lower = Value::map(Origin::Default);
    /// lower.insert("a", Value::string("1", Origin::Default));
    /// lower.insert("b", Value::string("2", Origin::Default));
    /// let env = Origin::Env { var: "APP_B".into() };
    /// let mut upper = Value::map(env.clone());
    /// upper.insert("b", Value::string("3", env.clone()));
    ///
    /// lower.merge(upper);
    /// assert_eq!(lower.get("a").unwrap().origin(), &Origin::Default);
    /// assert_eq!(lower.get("b").unwrap().origin(), &env);
    /// ```
    pub fn merge(&mut self, upper: Value) {
        if let (ValueKind::Map(lower), ValueKind::Map(_)) = (&mut self.kind, &upper.kind) {
            if upper.origin != Origin::Default {
                self.origin = upper.origin.clone();
            }
            let ValueKind::Map(upper) = upper.kind else {
                return;
            };
            for (key, value) in upper {
                match lower.get_mut(&key) {
                    Some(existing) => existing.merge(value),
                    None => {
                        lower.insert(key, value);
                    }
                }
            }
        } else {
            *self = upper;
        }
    }

    /// Like [`merge`](Self::merge), but a map at a path for which `whole`
    /// holds is replaced rather than merged.
    pub(crate) fn merge_where(
        &mut self,
        upper: Value,
        path: &mut Vec<String>,
        whole: &dyn Fn(&[String]) -> bool,
    ) {
        // A section written with nothing in it, as YAML reads `database:`
        // whose keys are all commented out: set, but empty.
        if matches!(
            (&self.kind, &upper.kind),
            (ValueKind::Map(_), ValueKind::Null)
        ) && !whole(path)
        {
            if upper.origin != Origin::Default {
                self.origin = upper.origin;
            }
            return;
        }
        let both_maps = matches!(
            (&self.kind, &upper.kind),
            (ValueKind::Map(_), ValueKind::Map(_))
        );
        if !both_maps || whole(path) {
            *self = upper;
            return;
        }
        // A table a source wrote counts as set, even when it is empty.
        if upper.origin != Origin::Default {
            self.origin = upper.origin.clone();
        }
        let (ValueKind::Map(lower), ValueKind::Map(upper)) = (&mut self.kind, upper.kind) else {
            return;
        };
        for (key, value) in upper {
            match lower.get_mut(&key) {
                Some(existing) => {
                    path.push(key);
                    existing.merge_where(value, path, whole);
                    path.pop();
                }
                None => {
                    lower.insert(key, value);
                }
            }
        }
    }

    /// What kind of value this is, for error messages.
    pub(crate) fn describe(&self) -> &'static str {
        match self.kind {
            ValueKind::Null => "null",
            ValueKind::Bool(_) => "a boolean",
            ValueKind::Int(_) => "an integer",
            ValueKind::Float(_) => "a float",
            ValueKind::String(_) => "a string",
            ValueKind::List(_) => "a list",
            ValueKind::Map(_) => "a map",
        }
    }

    /// Replaces this node's origin, leaving its children's alone.
    #[cfg_attr(not(feature = "yaml"), allow(dead_code))]
    pub(crate) fn set_root_origin(&mut self, origin: Origin) {
        self.origin = origin;
    }
}

/// Values display in TOML's inline syntax: `"text"`, `8080`, `[1, 2]`,
/// `{ a = 1 }`. TOML has no null, so a null displays as `null`.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ValueKind::Null => f.write_str("null"),
            ValueKind::Bool(b) => write!(f, "{b}"),
            ValueKind::Int(i) => write!(f, "{i}"),
            ValueKind::Float(x) => f.write_str(&float(*x)),
            ValueKind::String(s) => f.write_str(&quote(s)),
            ValueKind::List(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
            ValueKind::Map(map) if map.is_empty() => f.write_str("{}"),
            ValueKind::Map(map) => {
                f.write_str("{ ")?;
                for (i, (key, value)) in map.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{} = {value}", key_name(key))?;
                }
                f.write_str(" }")
            }
        }
    }
}

/// A float in TOML syntax: always with a point or an exponent.
fn float(x: f64) -> String {
    if x.is_nan() {
        "nan".into()
    } else if x.is_infinite() {
        if x > 0.0 { "inf".into() } else { "-inf".into() }
    } else {
        let s = format!("{x:?}");
        if s.contains(['.', 'e', 'E']) {
            s
        } else {
            format!("{s}.0")
        }
    }
}

/// A TOML basic string, quoted and escaped.
pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A TOML key: bare when it can be, quoted otherwise.
pub(crate) fn key_name(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        key.to_owned()
    } else {
        quote(key)
    }
}

/// Joins a key path for messages: `database.url`, `hosts[0]`.
pub(crate) fn join_path<S: AsRef<str>>(path: &[S]) -> String {
    let mut out = String::new();
    for segment in path {
        let segment = segment.as_ref();
        if !out.is_empty() && !segment.starts_with('[') {
            out.push('.');
        }
        out.push_str(segment);
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn s(v: &str) -> Value {
        Value::string(v, Origin::Default)
    }

    #[test]
    fn merging_keeps_the_origin_of_each_leaf() {
        let mut lower = Value::map(Origin::Default);
        lower.insert("db.url", s("a"));
        lower.insert("db.pool", s("5"));
        let file = Origin::File {
            path: "c.toml".into(),
            line: Some(3),
        };
        let mut upper = Value::map(file.clone());
        upper.insert("db.url", Value::string("b", file.clone()));

        lower.merge(upper);
        assert_eq!(lower.get("db.url").unwrap().as_str(), Some("b"));
        assert_eq!(lower.get("db.url").unwrap().origin(), &file);
        assert_eq!(lower.get("db.pool").unwrap().origin(), &Origin::Default);
    }

    #[test]
    fn a_scalar_over_a_map_replaces_it() {
        let mut lower = Value::map(Origin::Default);
        lower.insert("a.b", s("1"));
        let mut upper = Value::map(Origin::Default);
        upper.insert("a", s("x"));
        lower.merge(upper);
        assert_eq!(lower.get("a").unwrap().as_str(), Some("x"));
        assert!(lower.get("a.b").is_none());
    }

    #[test]
    fn lists_are_replaced_not_concatenated() {
        let list = |items: &[&str]| {
            Value::new(
                ValueKind::List(items.iter().map(|i| s(i)).collect()),
                Origin::Default,
            )
        };
        let mut lower = Value::map(Origin::Default);
        lower.insert("hosts", list(&["a", "b"]));
        let mut upper = Value::map(Origin::Default);
        upper.insert("hosts", list(&["c"]));
        lower.merge(upper);
        assert_eq!(lower.get("hosts").unwrap().to_string(), r#"["c"]"#);
    }

    #[test]
    fn values_display_as_inline_toml() {
        let mut map = Value::map(Origin::Default);
        map.insert("plain", s("a \"quoted\"\nline"));
        map.insert(
            "odd key",
            Value::new(ValueKind::Float(2.0), Origin::Default),
        );
        map.insert("n", Value::new(ValueKind::Int(-3), Origin::Default));
        assert_eq!(
            map.to_string(),
            r#"{ n = -3, "odd key" = 2.0, plain = "a \"quoted\"\nline" }"#
        );
        assert_eq!(
            Value::new(ValueKind::Float(f64::INFINITY), Origin::Default).to_string(),
            "inf"
        );
    }

    #[test]
    fn paths_join_with_dots_and_brackets() {
        assert_eq!(join_path(&["a", "b", "[0]", "c"]), "a.b[0].c");
    }

    #[test]
    fn origins_read_naturally() {
        let origin = Origin::DotEnv {
            path: Some(".env".into()),
            var: "APP_PORT".into(),
            line: 4,
        };
        assert_eq!(origin.to_string(), "APP_PORT in .env, line 4");
        let origin = Origin::File {
            path: "app.toml".into(),
            line: Some(2),
        };
        assert_eq!(origin.to_string(), "app.toml, line 2");
    }
}
