# sokkel-plugins

Plugins for an app, as programs in any language. A plugin is a folder with a `plugin.json` and a
program; the app finds it, shows what it says of itself, and runs it once a person has enabled it.
No plugin runs inside the app, and the crate opens no port.

- [The smallest plugin](#the-smallest-plugin)
- [In the app](#in-the-app)
- [plugin.json](#pluginjson)
- [A session](#a-session)
- [Plugins that ask one another](#plugins-that-ask-one-another)
- [Where plugins are](#where-plugins-are)
- [Safety](#safety)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Not included](#not-included)

## The smallest plugin

`hello/plugin.json`:

```json
{"name": "Hello", "description": "Says hello.", "run": ["/bin/sh", "hello.sh"]}
```

`hello/hello.sh`, which gets the words as its last argument:

```sh
printf '{"items": [{"title": "Hello"}]}'
```

It is started for each question, prints one JSON object and ends. What the object holds is between
the app and its plugins, but for `"cache": false`: the answer is of the moment, and not to be used
again. A program that ends with another status than 0 has failed, and the last line it wrote to
standard error says why.

## In the app

```rust,no_run
use sokkel_plugins::{Cancel, Plugins, Settings, common_folder, in_folders};

let home = std::env::home_dir().unwrap();
let plugins = Plugins::new(in_folders([common_folder(&home)]), Settings::default());
for found in plugins.found() {
    println!("{}", found.id); // to be shown with its manifest, or with what is wrong with it
}
plugins.enable("hello").unwrap(); // nothing of it has run before this
let answer = plugins.ask("hello", "Ada", &Cancel::new()).unwrap();
println!("{}", answer.value);
```

Every call blocks: an app with a window asks on another thread, and uses the `Cancel` when the
answer is no longer waited for. The program is then ended with what it started, all that is still in
its process group. `Settings` holds the limits (10 seconds and 1 MB unless told otherwise), the
variables a plugin is given, and those it is not, such as the app's tokens.

Ending a session can take half a second, so `disable`, `end_idle` and dropping the last `Plugins` are
not for the window's thread either.

## plugin.json

| Key | Is |
|---|---|
| `name` | What it is called. The folder's name is its id |
| `run` | The program and its arguments. `./` in front finds the program in the folder |
| `description`, `version` | Shown as they are |
| `mode` | `once`, the default, or `session` |
| `protocol` | 1, and may be left out. A later one than the app speaks is refused |
| `permissions` | What it reaches and why: `{"network": "Asks GitHub"}` |
| `offers` | What other plugins may ask of it: `[{"name": "search", "description": "..."}]` |
| `calls` | What it asks of others: `["github.search"]` |

Any other key is a section for one app, by the app's name, read with `Manifest::section`. The other
apps never see it, so one plugin can serve several.

## A session

With `"mode": "session"` the program stays, and each line on its standard input and output is one
JSON object:

```text
app     {"id":1,"method":"greet","params":{"name":"Ada"}}
plugin  {"id":1,"result":"Hello, Ada"}
app     {"id":2,"method":"greet","params":{}}
plugin  {"id":2,"error":"greet takes a name"}
app     {"id":3,"method":"greet","params":{}}
app     {"cancel":3}
```

Requests may be answered in any order. The session starts with the first `Plugins::call`, and ends
when its standard input closes: when the app goes, disables the plugin, or calls
`Plugins::end_idle`. A line that is no message or is too long ends it at once, with an error to
show. One that has died is started again by the next request and never by itself.

In Rust the plugin's side is `serve`:

```rust,no_run
use serde_json::json;

sokkel_plugins::serve(|request, _asked| match request.method.as_str() {
    "greet" => Ok(json!("hello")),
    other => Err(format!("there is no {other}")),
})
.unwrap();
```

## Plugins that ask one another

While it answers the app, a plugin in a session may ask another for something, always through the
app: `asked.call("github", "search", params)`. The app passes it on when the one has `github.search`
in its `calls`, the other has `search` in its `offers`, and both are enabled. For a plugin that is
off the failure has the code `not_enabled`, and the app does not turn it on.

The other plugin hears who asks in the request's `from`, which the app fills in from the program it
started. A call shares the time and the cancelling of the request it is made for, never leads back
to a plugin that is asking already, and goes at most four plugins deep. A plugin that runs once can
be asked, by the method `ask` with `{"words": "..."}`, but cannot ask.

## Where plugins are

`in_folders` looks in the folders the app names. `common_folder` is the one apps on a machine can
share, `~/.local/share/sokkel/plugins`; each app still enables a plugin for itself. `on_path` finds
programs by a prefix on the `PATH`. Those print their manifest when run with `manifest`, and are
asked for it once they are enabled.

## Safety

A plugin runs as the person who enabled it, with all they have access to. `permissions` is a promise
by its author, to be shown and not relied on: this is no sandbox. A plugin that calls another gets
through it what it was not given itself, so an app shows `calls` beside the permissions.

A program is ended with its process group. One that leaves the group on purpose is not ended with it.

## Examples

```bash
cargo run -p sokkel-plugins --example ask            # the plugins in the common folder
cargo run -p sokkel-plugins --example ask -- hello Ada
cargo run -p sokkel-plugins --example shout          # a session, typed by hand
```

## Features and dependencies

| Feature | Is | Adds |
|---|---|---|
| `host` (default) | The app's side | `rustix`, to end a program with its process group |
| `plugin` (default) | A plugin's side, in Rust | |

Without them the crate is the manifest and the messages, on `serde` and `serde_json`. It runs on
macOS and Linux.

## Not included

- A sandbox.
- What plugins add to an app, and how it is drawn.
- Keeping answers: `Answer::cache` says whether the app may.
- Installing and updating plugins.
