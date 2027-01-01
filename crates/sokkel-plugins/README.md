# sokkel-plugins

Plugins for an app, as programs in any language. A plugin is a folder with a `plugin.json` and a
program. The app finds the plugin and shows what it says about itself. The app runs it only after a
person has enabled it. No plugin runs inside the app, and the crate opens no port.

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

The app starts the program for each question. The program prints one JSON object and ends. The app
and its plugins decide what the object holds, with one exception. `"cache": false` means that the
answer is only for that moment, and must not be used again. If a program ends with a status other
than 0, it has failed. The last line that it wrote to standard error says why.

A program can also print plain text, such as `git branch`. The app then reads it with
`Plugins::output`, which adds zero or more arguments and gives the bytes.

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

Every call blocks. An app with a window must ask on another thread, and use the `Cancel` when it no
longer waits for the answer. The program is then ended together with what it started: all that is
still in its process group. `Settings` holds the limits (10 seconds and 1 MB by default). It also
holds the variables that a plugin gets, and those that it does not get, such as the app's tokens.

With `shows_errors: true`, all that a plugin writes to standard error also goes to the standard error
of the app. The line that ends a session because it is not a message goes there too. Use it in a
command for the authors of plugins.

The end of a session can take half a second. Thus, do not call `disable` or `end_idle`, or drop the
last `Plugins`, on the thread of the window.

## plugin.json

| Key | Is |
|---|---|
| `name` | The name of the plugin. The folder's name is its id |
| `run` | The program and its arguments. `./` in front finds the program in the folder |
| `description`, `version` | Shown as they are |
| `mode` | `once`, the default, or `session` |
| `protocol` | 1, and may be left out. If it is later than the app speaks, it is refused |
| `permissions` | What it reaches and why: `{"network": "Asks GitHub"}` |
| `offers` | What other plugins may ask of it: `[{"name": "search", "description": "..."}]` |
| `calls` | What it asks of others: `["github.search"]` |

Any other key is a section for one app. The key is the app's name, and the app reads the section
with `Manifest::section`. The other apps never see it, so one plugin can serve several apps.

[`schemas/plugin.schema.json`](schemas/plugin.schema.json) is a JSON Schema of these keys, for an
editor. It is also in the crate, as the text `MANIFEST_SCHEMA`. It accepts all other keys, because
each app has its own section. An app adds the schema of its section to `properties`, and gives the
full schema to the authors of its plugins. `Manifest::parse` does not use it.

## A session

With `"mode": "session"` the program continues to run. Each line on its standard input and output is
one JSON object:

```text
app     {"id":1,"method":"greet","params":{"name":"Ada"}}
plugin  {"id":1,"result":"Hello, Ada"}
app     {"id":2,"method":"greet","params":{}}
plugin  {"id":2,"error":"greet takes a name"}
app     {"id":3,"method":"greet","params":{}}
app     {"cancel":3}
```

A plugin may answer requests in any order. The session starts with the first `Plugins::call`. It
ends when its standard input closes: when the app ends, disables the plugin, or calls
`Plugins::end_idle`. A line that is not a message, or that is too long, ends the session at once,
with an error to show. If a session has died, the next request starts it again. It never starts by
itself.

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

While a plugin in a session answers the app, it may ask another plugin for something. It always asks
through the app: `asked.call("github", "search", params)`. The app passes the request on only if:

- the plugin that asks has `github.search` in its `calls`
- the other plugin has `search` in its `offers`
- both plugins are enabled

If a plugin is off, the failure has the code `not_enabled`, and the app does not turn the plugin on.

The `from` of the request tells the other plugin who asks. The app fills in `from`, from the program
that it started. A call has these limits:

- It shares the time and the cancellation of the request that it is made for.
- It never leads back to a plugin that already asks.
- It goes at most four plugins deep.

A plugin that runs once can be asked, by the method `ask` with `{"words": "..."}`, but it cannot
ask.

## Where plugins are

`in_folders` looks in the folders that the app names. `common_folder` is the folder that apps on a
machine can share, `~/.local/share/sokkel/plugins`. Each app still enables a plugin for itself.
`on_path` finds programs by a prefix on the `PATH`. Those programs print their manifest when they
are run with `manifest`. They are asked for it only after they are enabled.

## Safety

A plugin runs as the person who enabled it, with all the access that the person has. `permissions`
is a promise by its author. Show it, but do not rely on it: this is no sandbox. A plugin that calls
another plugin gets through it what it was not given itself. Thus an app shows `calls` beside the
permissions.

A program is ended with its process group. If a program leaves the group on purpose, it is not ended
with the group.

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
- A store of answers: `Answer::cache` says if the app may keep an answer.
- Installation and updates of plugins.
