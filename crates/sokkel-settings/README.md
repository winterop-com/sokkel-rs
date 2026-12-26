# sokkel-settings

Typed settings for Rust programs, similar to Python's
[pydantic-settings](https://docs.pydantic.dev/latest/concepts/pydantic_settings/).
Derive `Settings` on a serde struct, and load it from defaults, a `.env` file, a
TOML or YAML file, a secrets directory and environment variables.

Every value keeps its source. Thus an error names the variable, or the file and
line, that holds a bad value. A `settings` command can list each setting with
its source.

- [Quick start](#quick-start)
- [Sources and their order](#sources-and-their-order)
- [Variable names](#variable-names)
- [Nested settings](#nested-settings)
- [Secrets](#secrets)
- [Validation](#validation)
- [Errors](#errors)
- [Listing and example files](#listing-and-example-files)
- [Testing](#testing)
- [Recipes](#recipes)
- [Attributes](#attributes)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Compared with figment and confique](#compared-with-figment-and-confique)
- [Not included](#not-included)

The API documentation (`cargo doc -p sokkel-settings --open`) is the full
guide, with a tested example for every source, attribute and method.

## Quick start

```rust
use sokkel_settings::{Secret, Settings, Violations};
use serde::Deserialize;

/// The service's settings.
#[derive(Debug, Deserialize, Settings)]
#[settings(env_prefix = "APP_", config_env = "APP_CONFIG", validate = check)]
struct Config {
    /// The port to listen on.
    #[setting(default = 8080)]
    port: u16,
    /// The database.
    #[setting(nested)]
    database: Database,
}

#[derive(Debug, Deserialize, Settings)]
struct Database {
    /// Where the database is.
    #[setting(env = "DATABASE_URL", alias = "PG_URL")]
    url: String,
    /// The password.
    password: Option<Secret<String>>,
    /// How many connections to keep.
    #[setting(default = 5)]
    pool: u32,
}

fn check(config: &Config) -> Result<(), Violations> {
    let mut v = Violations::new();
    v.check(config.database.pool > 0, "database.pool", "must be at least 1");
    v.into_result()
}

// In a program: `let config = Config::load()?;`
// Here the variables are passed in, as tests do.
let config = Config::builder()
    .env_vars([("APP_PORT", "9090"), ("DATABASE_URL", "postgres://localhost/app")])
    .load()
    .unwrap();
assert_eq!(config.port, 9090);
assert_eq!(config.database.pool, 5);
```

If something is wrong, the crate reports every problem at once, each with its
key and source:

```text
cannot load settings, 3 problems:
  - port: invalid value: string "eighty", expected u16 (environment variable APP_PORT)
  - database.url: missing; set it in a config file or with DATABASE_URL or PG_URL
  - database.pool: invalid value: integer `-1`, expected u32 (app.toml, line 7)
```

## Sources and their order

The lowest precedence is first. Each source overrides the ones above it:

| | Source | Set with | Why it ranks here |
|---|---|---|---|
| 1 | Defaults | `#[setting(default = ...)]`, `#[setting(default)]` | In the code, documented, always there |
| 2 | `.env` file | `#[settings(dotenv = ".env")]`, `Builder::dotenv` | For the convenience of a developer: it only fills gaps, and never overrides what a deployment sets |
| 3 | Config file | `#[settings(config_file = "app.toml")]`, `Builder::file`, `Builder::optional_file` | Shared settings, often committed; one per environment through `config_env` |
| 4 | Secrets directory | `Builder::secrets_dir("/run/secrets")` | Mounted by the deployment; a committed file must not override it |
| 5 | Environment | the process environment, or `Builder::env_vars` | Set per process: an operator can override anything and not edit a file |

The secrets directory is above the config file, unlike in pydantic-settings, for
the reason in the table.

A higher source replaces the whole value of a setting, lists and maps included.
Only the tables of nested structs merge key by key. Thus a file can set
`database.url` while the environment sets `database.password`.

- **Defaults**: `default = expr` takes a value of the field's type, and may call
  functions or name `Self`. `default` alone uses the type's `Default`. An
  `Option` is `None` when nothing sets it.
- **`.env`**: comments, `export`, single quotes (literal), double quotes (with
  `\n`, `\t`, `\"`, `\\`), and quoted values over several lines. `$VARIABLES`
  are not expanded. The process environment is never changed, so child processes
  do not see `.env` values.
- **Config file**: TOML (`.toml`) or YAML (`.yaml`, `.yml`), chosen by
  extension.
  - `Builder::file` names a file that must exist, and `optional_file` names one
    that may not exist.
  - A malformed file is always an error, with its line.
  - The variable named by `config_env` (such as `APP_CONFIG`) points at the file
    to read instead, and that file must exist.
- **Secrets directory**: one file per setting. The name of the file is the name
  of the variable, in any case. The file holds the value, and one final newline
  is removed. A missing directory is not an error.
- **Environment**: names match and ignore case. Refer to the section below.
- **Custom providers**: anything that implements `Provider`, such as a vault
  client or parsed command-line flags. `Builder::provider` puts one on top.
  `Builder::sources` changes the order of the sources, leaves some out, or puts
  a provider anywhere.

```rust
use sokkel_settings::{Origin, Settings, Source, Value};

#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    #[setting(default = 8080)]
    port: u16,
    #[setting(default = String::from("info"))]
    log_level: String,
}

// .env fills gaps; the environment wins.
let config = Config::builder()
    .dotenv_contents("APP_PORT=7000\nAPP_LOG_LEVEL=debug\n")
    .env_vars([("APP_PORT", "9000")])
    .load()
    .unwrap();
assert_eq!((config.port, config.log_level.as_str()), (9000, "debug"));

// A fixed layer of site defaults, above the code's defaults only.
let origin = Origin::Custom { name: "site defaults".into() };
let mut site = Value::map(origin.clone());
site.insert("log_level", Value::string("warn", origin));
let config = Config::builder()
    .sources([Source::Defaults, Source::provider(site), Source::Env])
    .env_vars([("APP_PORT", "9000")])
    .load()
    .unwrap();
assert_eq!(config.log_level, "warn");
```

## Variable names

The variable of a setting is the prefix, then its key path in upper case. The
nested delimiter (`__` unless set) joins the keys. Thus `database.pool` under
`env_prefix = "APP_"` is `APP_DATABASE__POOL`.

- `#[setting(env = "NAME")]` replaces the derived name (with no prefix).
- `#[setting(alias = "OLD")]` adds names that continue to operate. The first one
  that is set wins.
- Serde's `rename` and `rename_all` change the key and the variable alike.

Variables are text, converted to the type of the field:

- numbers
- booleans from `true`/`false`, `yes`/`no`, `on`/`off`, `1`/`0`
- lists from `a, b` or `[a, b]`
- maps from `{ key = value }`
- enums from the name of a variant

```rust
use sokkel_settings::Settings;

#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    #[setting(env = "DATABASE_URL", alias = "PG_URL")]
    database_url: String,
    hosts: Vec<String>,
    #[setting(default)]
    verbose: bool,
}

let config = Config::builder()
    .env_vars([("PG_URL", "postgres://db"), ("APP_HOSTS", "a, b"), ("app_verbose", "yes")])
    .load()
    .unwrap();
assert_eq!(config.database_url, "postgres://db");
assert_eq!(config.hosts, ["a", "b"]);
assert!(config.verbose);
```

## Nested settings

`#[setting(nested)]` marks a field whose struct derives `Settings` itself. It is
a table in a file, and a key prefix in variable names. You can nest structs as
deep as you need. They keep their own defaults and validators.

```rust
use sokkel_settings::Settings;

#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    #[setting(nested)]
    database: Database,
}

#[derive(Debug, serde::Deserialize, Settings)]
struct Database {
    url: String,
    #[setting(default = 5)]
    pool: u32,
}

let config = Config::builder()
    .env_vars([("APP_DATABASE__URL", "postgres://db"), ("APP_DATABASE__POOL", "20")])
    .load()
    .unwrap();
assert_eq!((config.database.url.as_str(), config.database.pool), ("postgres://db", 20));
```

## Secrets

`Secret<T>` prints `[redacted]` in `Debug` and `Display`. `.expose()` gives the
value. It does not implement `Serialize`.

These fields are also masked in the listing and in error messages:

- fields of type `Secret<T>` or `Option<Secret<T>>`, through an alias too
- fields marked `#[setting(secret)]`. On a nested field, `secret` masks every
  setting inside

A type can hold a `Secret` deeper inside, such as a list of them. The crate
recognizes such a type when it is spelled out, but not through an alias. To be
sure, mark it `#[setting(secret)]`.

Messages from validation are shown as written. Thus, say what is wrong in them,
and do not repeat the value.

```rust
use sokkel_settings::{Secret, Settings};

#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    api_key: Secret<String>,
}

let config = Config::builder().env_vars([("APP_API_KEY", "s3cr3t")]).load().unwrap();
assert_eq!(config.api_key.expose(), "s3cr3t");
assert_eq!(format!("{config:?}"), "Config { api_key: Secret([redacted]) }");
```

## Validation

`#[settings(validate = path)]` names a function
`fn(&Self) -> Result<(), Violations>`. The loader runs it after every value has
its type. The loader adds where the value of each named key came from:

```rust
use sokkel_settings::{Settings, Violations};

#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "APP_", validate = Config::check)]
struct Config {
    #[setting(default = 8080)]
    port: u16,
}

impl Config {
    fn check(&self) -> Result<(), Violations> {
        let mut v = Violations::new();
        v.check(self.port >= 1024, "port", "must be 1024 or above");
        v.into_result()
    }
}

let error = Config::builder().env_vars([("APP_PORT", "80")]).load().unwrap_err();
assert_eq!(
    error.to_string(),
    "cannot load settings: port: must be 1024 or above (environment variable APP_PORT)"
);
```

## Errors

`Error` holds every problem found, not only the first. You can print its
`Display` as it is. `Error::problems` gives each `Problem` with its key and
`Origin`, for programs that report them in their own way.

If a source cannot be read, the load stops before it looks at values. Examples
are a missing required file, a syntax error with its line, and a provider that
fails.

## Listing and example files

`Builder::explain` returns every setting with its value (secrets masked), its
source, its variables and its doc. It also returns the keys that a file set but
no setting reads (often typos). It does not deserialize, so it operates when the
load fails. Print it from a `settings` subcommand:

```text
port = 9090
  from environment variable APP_PORT
  env APP_PORT
  The port to listen on.

database.pool = 9
  from app.toml, line 5
  env APP_DATABASE__POOL
  How many connections to keep.
```

The struct writes its own example files from its docs and defaults:

- `Settings::template()` (TOML)
- `Settings::template_for(Format::Yaml)`
- `Settings::env_template()` (a `.env` file)

Every setting is there with its doc and its variables (aliases included). It
shows its default, or a placeholder marked `Required.`, `Optional.` or secret.
The value of a secret is never written.

A bare `#` comments out a setting, and `# ` starts an explanation. Thus a file
loads as the defaults do. If you remove a `#`, you get the value shown:

```toml
# The port to listen on.
# Environment: APP_PORT
#port = 8080

# The database.
[database]

# Where the database is.
# Environment: DATABASE_URL, PG_URL
# Required.
#url = ""
```

```yaml
# The port to listen on.
# Environment: APP_PORT
#port: 8080

# The database.
database:
  # Where the database is.
  # Environment: DATABASE_URL, PG_URL
  # Required.
  #url: ""
```

```sh
# The port to listen on.
#APP_PORT=8080

# The database.
# [database]

# Where the database is.
# Also read: PG_URL
# Required.
#DATABASE_URL=
```

If the field of a nested struct has a serde default, the whole struct is
commented out, header included. The reason is that an empty table would also
stop that default.

## Testing

Tests must not depend on the environment of the machine, and must not change it.
The builder takes what a test needs instead:

- `env_vars` replaces the process environment with a map, and `no_env` with an
  empty one.
- `dotenv_contents` gives `.env` entries as a string.
- `provider` with a `Value` replaces a file.
- `no_file` and `no_dotenv` ignore the files that the struct names.

```rust
use sokkel_settings::{Builder, Problem, Settings};

#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "APP_", config_file = "app.toml", dotenv = ".env")]
struct Config {
    #[setting(env = "DATABASE_URL")]
    database_url: String,
}

fn hermetic() -> Builder<Config> {
    Config::builder().no_env().no_file().no_dotenv()
}

let error = hermetic().load().unwrap_err();
assert!(matches!(&error.problems()[0], Problem::Missing { key, .. } if key == "database_url"));

let config = hermetic().env_vars([("DATABASE_URL", "postgres://test")]).load().unwrap();
assert_eq!(config.database_url, "postgres://test");
```

## Recipes

### Twelve-factor services

Keep all configuration in the environment. Use a prefix for the service's own
settings and `env = "..."` for names shared with other tools. Read nothing from
files.

```rust,no_run
use sokkel_settings::{Settings, Source};

#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "BILLING_")]
struct Config {
    #[setting(env = "PORT", default = 8080)]
    port: u16,
    #[setting(env = "DATABASE_URL")]
    database_url: String,
    #[setting(default = String::from("info"))]
    log_level: String,
}

fn main() -> Result<(), sokkel_settings::Error> {
    // Only defaults and the environment: no .env or config file can sneak in.
    let config = Config::builder().sources([Source::Defaults, Source::Env]).load()?;
    println!("listening on {}", config.port);
    Ok(())
}
```

### Docker and Kubernetes secrets

Docker mounts secrets as files in `/run/secrets`. Kubernetes mounts the keys of
a Secret as files in a volume. Give each file (or key) the name of the setting's
variable, and point `secrets_dir` at the directory. A missing directory is not
an error, so the same binary runs outside a container.

```rust,no_run
use sokkel_settings::{Secret, Settings};

#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "APP_")]
struct Config {
    #[setting(nested)]
    database: Database,
}

#[derive(Debug, serde::Deserialize, Settings)]
struct Database {
    url: String,
    password: Secret<String>,
}

fn main() -> Result<(), sokkel_settings::Error> {
    let config = Config::builder().secrets_dir("/run/secrets").load()?;
    println!("connecting to {}", config.database.url);
    Ok(())
}
```

```yaml
# Kubernetes: the Secret's keys become files named like the variables.
apiVersion: v1
kind: Secret
metadata:
  name: app-secrets
stringData:
  APP_DATABASE__PASSWORD: hunter2
---
# In the pod spec:
#   volumes:
#     - name: secrets
#       secret: { secretName: app-secrets }
#   containers:
#     - volumeMounts:
#         - { name: secrets, mountPath: /run/secrets, readOnly: true }
```

### A config file per environment

Commit a file per environment, and choose one with a variable at start-up.
`config_file` is the default for local runs. `config_env` overrides it, and the
file that it names must exist.

```rust,no_run
use sokkel_settings::Settings;

#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "APP_", config_env = "APP_CONFIG", config_file = "config/local.toml")]
struct Config {
    #[setting(default = 8080)]
    port: u16,
}

fn main() -> Result<(), sokkel_settings::Error> {
    // APP_CONFIG=config/production.toml ./service
    let config = Config::load()?;
    println!("listening on {}", config.port);
    Ok(())
}
```

Variables still override the file. Thus an operator can change one setting for
one process and not edit the file.

### Example files

Generate the example files from the struct and commit them. Then the settings
that a service reads and the files that document them always agree. One test
writes the files when asked, and fails when they are out of date:

```rust,ignore
use sokkel_settings::{Format, Settings};

#[test]
fn example_files_are_current() {
    let files = [
        ("app.example.toml", Config::template()),
        ("app.example.yaml", Config::template_for(Format::Yaml)),
        (".env.example", Config::env_template()),
    ];
    for (path, written) in files {
        if std::env::var_os("UPDATE_EXAMPLES").is_some() {
            std::fs::write(path, &written).unwrap();
        }
        let checked_in = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            checked_in == written,
            "{path} is out of date: run the tests with UPDATE_EXAMPLES=1"
        );
    }
}
```

CI runs the tests. If a change to the doc, default or name of a setting does not
update the files, the build fails. `UPDATE_EXAMPLES=1 cargo test` writes them
again. The diff shows what changes for a reader of the files. To write YAML, you
need no cargo feature.

### Command-line tools

This tool:

- reads a config file from the user's config directory, if there is one
- takes flags above everything else, through a `Provider`
- has `settings` and `init` subcommands, built on `explain` and `template`

```rust,no_run
use sokkel_settings::{Origin, Settings, Value};

/// Settings for the `fetch` tool.
#[derive(Debug, serde::Deserialize, Settings)]
#[settings(env_prefix = "FETCH_")]
struct Config {
    /// How many downloads to run at once.
    #[setting(default = 4)]
    jobs: u8,
    /// Where downloads go.
    #[setting(default = String::from("."))]
    output: String,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let file = std::env::var("HOME").map(|home| format!("{home}/.config/fetch/config.toml"))?;

    // Flags as the top layer, each value naming the flag that set it.
    let mut flags = Value::map(Origin::Custom { name: "command line".into() });
    if let Some(i) = args.iter().position(|a| a == "--jobs") {
        let value = args.get(i + 1).cloned().unwrap_or_default();
        flags.insert("jobs", Value::string(value, Origin::Custom { name: "--jobs".into() }));
    }
    let builder = Config::builder().optional_file(&file).provider(flags);

    match args.first().map(String::as_str) {
        Some("settings") => print!("{}", builder.explain()?),
        Some("init") => std::fs::write(&file, Config::template())?,
        _ => {
            let config = builder.load()?;
            println!("{} jobs into {}", config.jobs, config.output);
        }
    }
    Ok(())
}
```

## Attributes

On the struct, `#[settings(...)]`:

| Attribute | Meaning |
|---|---|
| `env_prefix = "APP_"` | Prefix of derived variable names; none by default |
| `nested_delimiter = "__"` | Joins nested keys in variable names |
| `config_env = "APP_CONFIG"` | Variable that names the config file |
| `config_file = "app.toml"` | Config file read if present |
| `dotenv = ".env"` | `.env` file read if present |
| `validate = path` | `fn(&Self) -> Result<(), Violations>`, run after loading |

On a field, `#[setting(...)]`:

| Attribute | Meaning |
|---|---|
| `default` | The type's `Default` |
| `default = expr` | This value, of the field's type; its type must implement `Serialize` |
| `env = "NAME"` | Variable to read instead of the derived one |
| `alias = "NAME"` | A further variable; may repeat |
| `nested` | A struct that derives `Settings` itself |
| `secret` | Mask the value, when its type is not `Secret`; on a `nested` field, every setting in it |

The crate obeys serde's `rename`, `rename_all`, `default`, `skip`,
`deserialize_with` and `with`. It refuses `flatten` at compile time.

## Examples

Runnable programs in [`examples/`](examples):

| Example | Shows |
|---|---|
| `basic` | Defaults and the environment; `APP_PORT=9000 cargo run --example basic` |
| `nested` | Nested structs, their variable names, a walk through the schema |
| `secrets` | `Secret<T>`, `#[setting(secret)]`, a secrets directory |
| `validation` | Validators on a struct and a nested one, all problems reported |
| `yaml` | A YAML file, and an error that points at its line |
| `layered` | Every source at once, and the listing of where each value came from |
| `explain` | A `settings` command: `explain`, `toml`, `yaml`, `env` and `check` |
| `provider` | Command-line flags as a provider, and a layer placed mid-order |
| `testing` | Hermetic tests; `cargo test --example testing` |

## Features and dependencies

`toml` (the `toml` crate's parser) and `yaml` (`saphyr`) are on by default.
Without them the library depends on serde alone. If the format of a file is off,
the crate refuses the file with a message that names the feature.

These parts are this crate's own: the value tree, the merge, the deserializer,
the `.env` parser and the error type.

## Compared with figment and confique

What this crate does that they do not:

- The source of each value, down to the line. Errors and the listing name the
  file and line, the variable, the `.env` entry or the secret file.
  [figment](https://docs.rs/figment) tracks the provider and file but not the
  line. [confique](https://docs.rs/confique) names the source of a layer that
  fails.
- Every problem at once. When the whole struct fails, each field is checked on
  its own, so missing and malformed values are listed together.
- A `.env` fallback that does not change the process environment, and a secrets
  directory, as pydantic-settings has.
- A listing of every setting with its value, source and doc, and of keys that no
  setting reads.
- Variable names derived from a prefix and the key path, with per-field names
  and aliases. confique needs a variable named on each field. figment derives
  names from a prefix and can remap them with a closure, but has no per-field
  names or aliases.
- `Secret<T>` masked in `Debug`, in listings and in error messages.

What they do that this crate does not:

- figment has profiles (`dev`, `release`) and many providers. It is mature and
  widely used, notably by Rocket.
- figment and confique read JSON (confique also JSON5) and layer any number of
  files. This crate reads one config file, plus custom providers.
- confique writes templates in JSON5 as well as TOML and YAML. It checks the
  types of each layer on its own as a partial struct. This crate also writes a
  `.env` template.
- figment maps environment variables onto any key, including the keys of a map
  field. This crate maps only declared settings, and takes maps as
  `{ key = value }` in one variable.
- Both have years of use. This crate is new.

## Not included

Possible later work:

- command-line arguments as a source (use a `Provider` meanwhile)
- a reload when a file changes
- remote sources
- JSON
- more than one config file
- profiles
