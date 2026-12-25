//! The lines of a session. Each is one JSON object, both ways.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The method by which a plugin asks the host to pass a [`Call`] to another plugin.
pub const CALL: &str = "plugins.call";

/// The variable that tells a plugin the longest line, in bytes, that the host reads.
pub const LINE_LIMIT: &str = "SOKKEL_PLUGIN_LINE_LIMIT";

/// The code of a failure because the plugin that was called is not enabled. The host never enables
/// one by itself, so the caller can say what to turn on.
pub const NOT_ENABLED: &str = "not_enabled";

/// One line. Each side counts the ids of its own requests, so an id says nothing without knowing who
/// asked.
///
/// ```
/// use sokkel_plugins::Message;
///
/// let line = r#"{"id":1,"method":"greet","params":{"name":"Ada"}}"#;
/// let Message::Request(request) = serde_json::from_str(line).unwrap() else { panic!() };
/// assert_eq!(request.method, "greet");
///
/// let failed: Message = serde_json::from_str(r#"{"id":1,"error":"nobody there"}"#).unwrap();
/// assert_eq!(failed, Message::Failure { id: 1, error: "nobody there".into(), code: None });
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Message {
    /// Asks for something: `{"id": 1, "method": "greet", "params": {}}`.
    Request(Request),
    /// Why a request failed: `{"id": 1, "error": "nobody there"}`.
    Failure {
        /// The request's.
        id: u64,
        /// What went wrong, for a person.
        error: String,
        /// What went wrong, for a program, such as [`NOT_ENABLED`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    /// What a request gave: `{"id": 1, "result": {}}`.
    Success {
        /// The request's.
        id: u64,
        /// Its answer.
        result: Value,
    },
    /// Says that a request's answer is no longer waited for: `{"cancel": 1}`.
    Cancel {
        /// The request's id.
        cancel: u64,
    },
}

/// A request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Told apart by this from the asker's other requests.
    pub id: u64,
    /// What is asked for.
    pub method: String,
    /// What it is asked with.
    #[serde(default)]
    pub params: Value,
    /// The plugin that asks, by its id. The host says so, from the program it started; none when it
    /// asks for itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// What a plugin asks of another, as the params of [`CALL`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    /// The host's request it is answering meanwhile. The call ends with it.
    #[serde(rename = "for")]
    pub during: u64,
    /// The other plugin's id.
    pub plugin: String,
    /// One of the methods it offers.
    pub method: String,
    /// What it is asked with.
    #[serde(default)]
    pub params: Value,
}
