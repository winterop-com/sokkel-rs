//! What a plugin says of itself, in its `plugin.json`.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The version of the protocol that this crate uses. A manifest that asks for a later one is
/// refused.
pub const PROTOCOL: u32 = 1;

/// The JSON Schema (draft 7) of the common part of a `plugin.json`, as text.
///
/// It is for the authors of plugins: an editor shows the keys and marks a mistake.
/// [`Manifest::parse`] does not use it. An app adds its own section to `properties`, and gives the
/// result to its authors. It can also keep the full schema in a file, and compare the common part
/// in a test.
///
/// ```
/// use serde_json::{Value, json};
///
/// let mut schema: Value = serde_json::from_str(sokkel_plugins::MANIFEST_SCHEMA).unwrap();
/// schema["properties"]["launcher"] = json!({
///     "type": "object",
///     "properties": {"keyword": {"type": "string"}},
/// });
/// assert_eq!(schema["properties"]["name"]["type"], "string");
/// ```
pub const MANIFEST_SCHEMA: &str = include_str!("../schemas/plugin.schema.json");

/// How a plugin's program runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Once for each question. The words are its last argument. It prints one JSON object and ends.
    #[default]
    Once,
    /// It continues to run, and answers requests as JSON lines until its standard input closes.
    Session,
}

/// Something that a plugin does for the app and for other plugins, by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Method {
    /// The name to call it by.
    pub name: String,
    /// What it does, in a sentence.
    #[serde(default)]
    pub description: String,
}

/// A `plugin.json`.
///
/// All other fields are sections, each for one app, by the app's name. An app reads its own section
/// with [`Manifest::section`] and never gets the others.
///
/// ```
/// use sokkel_plugins::{Manifest, Mode};
///
/// let manifest = Manifest::parse(
///     r#"{
///         "name": "Hello",
///         "description": "Says hello.",
///         "run": ["/bin/sh", "hello.sh"],
///         "permissions": {"network": "Asks a server for the greeting"},
///         "launcher": {"keyword": "hi"}
///     }"#,
/// )
/// .unwrap();
/// assert_eq!(manifest.mode, Mode::Once);
///
/// #[derive(serde::Deserialize)]
/// struct Launcher {
///     keyword: String,
/// }
/// let own: Option<Launcher> = manifest.section("launcher").unwrap();
/// assert_eq!(own.unwrap().keyword, "hi");
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// What it is called, for a person.
    pub name: String,
    /// Its version, as its author writes it.
    #[serde(default)]
    pub version: String,
    /// What it does, in a sentence.
    #[serde(default)]
    pub description: String,
    /// The program and its arguments. If the program starts with `./`, it is in the plugin's
    /// folder.
    pub run: Vec<String>,
    /// How the program runs.
    #[serde(default)]
    pub mode: Mode,
    /// The protocol that it uses. [`PROTOCOL`] when left out.
    #[serde(default = "protocol")]
    pub protocol: u32,
    /// What it reaches, by name, and why: `{"network": "Asks GitHub"}`. It is a promise to show
    /// before the plugin is enabled. Nothing makes the program keep it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub permissions: BTreeMap<String, String>,
    /// What other plugins can ask of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<Method>,
    /// What it asks of other plugins, as an id and a method: `github.search`. The host refuses any
    /// other call. The other plugin runs with its own permissions. Thus, before a person enables
    /// this plugin, show that it gets those permissions through the other one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<String>,
    /// The apps' own sections, by the app's name.
    #[serde(flatten)]
    pub sections: BTreeMap<String, Value>,
}

fn protocol() -> u32 {
    PROTOCOL
}

impl Manifest {
    /// Reads a manifest, or says what is wrong with it.
    pub fn parse(json: &str) -> Result<Self, String> {
        let manifest: Self = serde_json::from_str(json).map_err(|error| error.to_string())?;
        if manifest.name.trim().is_empty() {
            return Err("name is empty".to_owned());
        }
        if manifest
            .run
            .first()
            .is_none_or(|program| program.is_empty())
        {
            return Err("run names no program".to_owned());
        }
        let named = |call: &&String| {
            let parts = call.split_once('.');
            parts.is_none_or(|(id, method)| !is_id(id) || method.is_empty())
        };
        if let Some(call) = manifest.calls.iter().find(named) {
            return Err(format!(
                "calls: {call} is no plugin and method, as github.search is"
            ));
        }
        if manifest.protocol == 0 || manifest.protocol > PROTOCOL {
            return Err(format!(
                "it speaks protocol {}, and this app speaks {PROTOCOL}",
                manifest.protocol
            ));
        }
        Ok(manifest)
    }

    /// The section for the app called `app`, if there is one.
    pub fn section<T: DeserializeOwned>(&self, app: &str) -> Result<Option<T>, String> {
        let section = self.sections.get(app).cloned();
        section
            .map(|section| {
                serde_json::from_value(section).map_err(|error| format!("{app}: {error}"))
            })
            .transpose()
    }
}

/// Whether `id` can name a plugin. It has lowercase letters, digits and hyphens. It starts with a
/// letter, and ends with a letter or a digit.
///
/// ```
/// assert!(sokkel_plugins::is_id("git-hub2"));
/// assert!(!sokkel_plugins::is_id("../x"));
/// ```
pub fn is_id(id: &str) -> bool {
    let of = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let bytes = id.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_lowercase)
        && bytes.last().is_some_and(|last| of(*last))
        && bytes.iter().all(|byte| of(*byte) || *byte == b'-')
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn what_is_wrong_is_said() {
        for (json, says) in [
            ("{", "EOF"),
            (r#"{"name":" ","run":["x"]}"#, "name is empty"),
            (r#"{"name":"a","run":[]}"#, "no program"),
            (r#"{"name":"a","run":["x"],"protocol":2}"#, "protocol 2"),
            (r#"{"name":"a","run":["x"],"calls":["jq"]}"#, "calls: jq"),
            (r#"{"name":"a","run":["x"],"mode":"twice"}"#, "twice"),
        ] {
            let said = Manifest::parse(json).unwrap_err();
            assert!(said.contains(says), "{said}");
        }
    }

    #[test]
    fn the_schema_has_the_keys_of_the_manifest() {
        let schema: Value = serde_json::from_str(MANIFEST_SCHEMA).unwrap();
        let keys = |value: &Value| -> Vec<String> {
            let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        };
        // a new field does not compile here, and then it must also go into the schema
        let full = serde_json::to_value(Manifest {
            name: "a".to_owned(),
            version: "1".to_owned(),
            description: "b".to_owned(),
            run: vec!["x".to_owned()],
            mode: Mode::Once,
            protocol: PROTOCOL,
            permissions: BTreeMap::from([("network".to_owned(), "c".to_owned())]),
            offers: vec![Method {
                name: "find".to_owned(),
                description: "d".to_owned(),
            }],
            calls: vec!["other.find".to_owned()],
            sections: BTreeMap::new(),
        })
        .unwrap();
        let mut in_schema = keys(&schema["properties"]);
        in_schema.retain(|key| key != "$schema");
        assert_eq!(in_schema, keys(&full));
        let method = &schema["properties"]["offers"]["items"]["properties"];
        assert_eq!(keys(method), keys(&full["offers"][0]));

        for key in keys(&full) {
            let mut without = full.clone();
            without.as_object_mut().unwrap().remove(&key);
            let required = schema["required"].as_array().unwrap().contains(&json!(key));
            let read = Manifest::parse(&without.to_string());
            assert_eq!(read.is_err(), required, "{key}");
        }
        assert_eq!(schema["properties"]["protocol"]["enum"], json!([PROTOCOL]));
        assert_eq!(
            schema["properties"]["mode"]["enum"],
            json!([Mode::Once, Mode::Session])
        );
    }

    #[test]
    fn a_section_of_another_shape_is_refused_and_a_missing_one_is_none() {
        let manifest = Manifest::parse(r#"{"name":"a","run":["x"],"one":3}"#).unwrap();
        assert!(
            manifest
                .section::<String>("one")
                .unwrap_err()
                .starts_with("one: ")
        );
        assert_eq!(manifest.section::<String>("two"), Ok(None));
    }
}
