//! Plugins for an app, as programs in any language.
//!
//! A plugin is a folder with a `plugin.json` ([`Manifest`]) and a program. The app finds the folders
//! ([`in_folders`]), shows what each plugin says of itself, and runs it once a person has enabled it
//! ([`Plugins`]). No plugin runs inside the app.
//!
//! # Two ways to run
//!
//! **Once**, unless the manifest says otherwise. The program is started for each question with the
//! words as its last argument, prints one JSON object and ends. What is in the object is between the
//! app and its plugins, but for `"cache": false`, which says that the answer is of the moment.
//! A program that ends with another status than 0 has failed, and the last line it wrote to standard
//! error says why. This is a whole plugin:
//!
//! ```json
//! {"name": "Hello", "run": ["/bin/sh", "hello.sh"]}
//! ```
//!
//! ```sh
//! printf '{"items": [{"title": "Hello"}]}'
//! ```
//!
//! **A session**, with `"mode": "session"`. The program stays, and each line on its standard input
//! and output is a [`Message`]:
//!
//! ```text
//! app     {"id":1,"method":"greet","params":{"name":"Ada"}}
//! plugin  {"id":1,"result":"Hello, Ada"}
//! app     {"id":2,"method":"greet","params":{}}
//! app     {"cancel":2}
//! ```
//!
//! It ends when its standard input closes. A line that is no message, or is too long, ends it at
//! once. It is started again by the next request, never by itself. In Rust, `serve` is its loop.
//!
//! # Plugins that ask one another
//!
//! A plugin in a session may ask another for something while it answers the app, always through the
//! app: a request with the method [`CALL`] and a [`Call`]. The one that asks declares
//! `"calls": ["github.search"]`, the other has the method in `offers`, and both are enabled, or the
//! app refuses; for one that is off the failure has the code [`NOT_ENABLED`]. The other hears who
//! asks in the request's `from`, which the app fills in. A call
//! shares the time and the cancelling of the request it is made for, and never leads back to a plugin
//! that is asking already. A plugin that runs once can be asked, but cannot ask.
//!
//! # What this does not do
//!
//! A plugin runs as the person who enabled it, with all they have access to. `permissions` is what
//! its author promises, to be shown and not relied on. This is no sandbox. A plugin is ended with its
//! process group, and what has left that group stays.
//!
//! # Features
//!
//! `host` is for the app and `plugin` for a plugin written in Rust; both are on by default. Without
//! them the crate is the manifest and the messages. It runs on Unix.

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
pub use manifest::{Manifest, Method, Mode, PROTOCOL, is_id};
pub use message::{CALL, Call, LINE_LIMIT, Message, NOT_ENABLED, Request};
#[cfg(feature = "plugin")]
pub use plugin::{Asked, CallError, serve, serve_on};
