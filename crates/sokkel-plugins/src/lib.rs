//! Plugins for an app, as programs in any language.
//!
//! A plugin is a folder with a `plugin.json` ([`Manifest`]) and a program. The app finds the
//! folders ([`in_folders`]) and shows what each plugin says of itself. It runs a plugin only after
//! a person has enabled it ([`Plugins`]). No plugin runs inside the app.
//!
//! # Two ways to run
//!
//! **Once**, unless the manifest says otherwise. The program is started for each question, with the
//! words as its last argument. It prints one JSON object and ends. The app and its plugins decide
//! what is in the object. There is one exception: `"cache": false` says that the answer is true
//! only now.
//!
//! A program that ends with another status than 0 has failed. The last line that it wrote to
//! standard error says why. This is a whole plugin:
//!
//! ```json
//! {"name": "Hello", "run": ["/bin/sh", "hello.sh"]}
//! ```
//!
//! ```sh
//! printf '{"items": [{"title": "Hello"}]}'
//! ```
//!
//! **A session**, with `"mode": "session"`. The program continues to run, and each line on its
//! standard input and output is a [`Message`]:
//!
//! ```text
//! app     {"id":1,"method":"greet","params":{"name":"Ada"}}
//! plugin  {"id":1,"result":"Hello, Ada"}
//! app     {"id":2,"method":"greet","params":{}}
//! app     {"cancel":2}
//! ```
//!
//! It ends when its standard input closes. A line that is not a message, or is too long, ends it at
//! once. The next request starts it again. It never starts by itself. In Rust, `serve` is its loop.
//!
//! # Plugins that ask one another
//!
//! A plugin in a session can ask another for something while it answers the app. It always asks
//! through the app, with a request that has the method [`CALL`] and a [`Call`].
//!
//! - The plugin that asks declares `"calls": ["github.search"]`.
//! - The other plugin has the method in `offers`.
//! - Both are enabled.
//!
//! If one of these is not true, the app refuses. If the other plugin is not enabled, the failure
//! has the code [`NOT_ENABLED`]. The request's `from` says who asks, and the app fills it in.
//!
//! A call shares the time limit and the cancellation of the request that it is made for. It never
//! leads back to a plugin that already asks. A plugin that runs once can be asked, but cannot ask.
//!
//! # Help for the authors
//!
//! [`MANIFEST_SCHEMA`] is a JSON Schema of the common part of a `plugin.json`. An app adds its own
//! section, and an editor then shows the keys and marks a mistake.
//!
//! # What this does not do
//!
//! A plugin runs as the person who enabled it, with access to all that they have access to.
//! `permissions` is what its author promises. Show it, but do not rely on it. This is not a
//! sandbox. A plugin is ended with its process group. A process that has left that group continues
//! to run.
//!
//! # Features
//!
//! `host` is for the app, and `plugin` is for a plugin written in Rust. Both are on by default.
//! Without them, the crate is the manifest and the messages. It runs on Unix.

#![warn(missing_docs)]

mod error;
#[cfg(feature = "host")]
mod host;
mod manifest;
mod message;
#[cfg(feature = "plugin")]
mod plugin;

pub use error::Error;
#[cfg(feature = "host")]
pub use host::{
    ASK, Answer, Cancel, Found, Limits, Origin, Plugins, Settings, common_folder, in_folders,
    on_path,
};
pub use manifest::{MANIFEST_SCHEMA, Manifest, Method, Mode, PROTOCOL, is_id};
pub use message::{CALL, Call, LINE_LIMIT, Message, NOT_ENABLED, Request};
#[cfg(feature = "plugin")]
pub use plugin::{Asked, CallError, serve, serve_on};
