//! Why settings could not be loaded.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use crate::value::Origin;

/// Settings could not be loaded. It holds every problem that was found,
/// not only the first: all bad and missing values, or all sources that
/// could not be read.
///
/// Sources are read first. If any source fails, the values are not
/// checked, because they would be incomplete. Validation runs only after
/// every value has its type.
///
/// ```text
/// cannot load settings, 2 problems:
///   - port: invalid value: string "eighty", expected u16 (environment variable APP_PORT)
///   - database.url: missing; set it in a config file or with APP_DATABASE__URL or DATABASE_URL
/// ```
///
/// Its `Display` is ready to print as it is. If `main` returns early with
/// this error, the operator gets all the details:
///
/// ```
/// use sokkel_settings::{Problem, Settings};
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     port: u16,
///     #[setting(nested)]
///     database: Database,
/// }
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// struct Database {
///     #[setting(alias = "DATABASE_URL")]
///     url: String,
/// }
///
/// let error = Config::builder().env_vars([("APP_PORT", "eighty")]).load().unwrap_err();
/// assert_eq!(
///     error.to_string(),
///     "cannot load settings, 2 problems:\n\
///      \x20 - port: invalid value: string \"eighty\", expected u16 (environment variable APP_PORT)\n\
///      \x20 - database.url: missing; set it in a config file or with APP_DATABASE__URL or DATABASE_URL"
/// );
///
/// // Programs can also go through the problems one by one.
/// for problem in error.problems() {
///     match problem {
///         Problem::Missing { key, env } => assert_eq!((key.as_str(), env.len()), ("database.url", 2)),
///         Problem::Value { key, .. } => assert_eq!(key, "port"),
///         other => unreachable!("{other}"),
///     }
/// }
/// ```
#[derive(Debug, Clone)]
pub struct Error {
    problems: Vec<Problem>,
}

impl Error {
    pub(crate) fn new(problems: Vec<Problem>) -> Self {
        Self { problems }
    }

    /// The problems, in the order found.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { port: u16, host: String }
    /// let error = Config::builder().no_env().load().unwrap_err();
    /// let keys: Vec<&str> = error.problems().iter().filter_map(|p| p.key()).collect();
    /// assert_eq!(keys, ["port", "host"]);
    /// ```
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.problems.as_slice() {
            [] => f.write_str("cannot load settings"),
            [one] => write!(f, "cannot load settings: {one}"),
            many => {
                write!(f, "cannot load settings, {} problems:", many.len())?;
                for problem in many {
                    write!(f, "\n  - {problem}")?;
                }
                Ok(())
            }
        }
    }
}

/// Its message names every problem, so it gives none as its `source`. If
/// it did, an error report (such as anyhow's "Caused by") would print each
/// one twice. The problems are in [`Error::problems`].
impl std::error::Error for Error {}

/// One thing that is wrong with the settings or their sources. Its
/// `Display` is a single line. The line names the key or file and, where
/// known, where the value came from.
///
/// ```
/// use sokkel_settings::{Origin, Problem, Settings, Violations};
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_", validate = check)]
/// struct Config {
///     #[setting(default = 5)]
///     pool: u32,
/// }
///
/// fn check(config: &Config) -> Result<(), Violations> {
///     let mut v = Violations::new();
///     v.check(config.pool <= 100, "pool", "must be at most 100");
///     v.into_result()
/// }
///
/// let error = Config::builder().env_vars([("APP_POOL", "500")]).load().unwrap_err();
/// let problem = &error.problems()[0];
/// assert!(matches!(problem, Problem::Invalid { .. }));
/// assert_eq!(problem.key(), Some("pool"));
/// assert_eq!(problem.origin(), Some(&Origin::Env { var: "APP_POOL".into() }));
/// assert_eq!(problem.to_string(), "pool: must be at most 100 (environment variable APP_POOL)");
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Problem {
    /// A file or directory could not be read.
    Read {
        /// What was being read.
        path: PathBuf,
        /// Why it failed.
        error: Arc<io::Error>,
    },
    /// A config file that had to exist does not.
    NotFound {
        /// The file.
        path: PathBuf,
        /// The variable that named it, if one did.
        via: Option<String>,
    },
    /// A config file whose extension is not `.toml`, `.yaml` or `.yml`.
    UnknownFormat {
        /// The file.
        path: PathBuf,
    },
    /// A config file in a format whose cargo feature is off.
    FormatDisabled {
        /// The file.
        path: PathBuf,
        /// The feature that reads it.
        feature: &'static str,
    },
    /// A config or `.env` file that does not parse.
    Syntax {
        /// The file, or `None` for `.env` contents given as a string.
        path: Option<PathBuf>,
        /// The 1-based line, when known.
        line: Option<usize>,
        /// What the parser said.
        message: String,
    },
    /// A required setting that no source supplied.
    Missing {
        /// The dotted key.
        key: String,
        /// The variables that could have supplied it.
        env: Vec<String>,
    },
    /// A value that does not fit the setting's type.
    Value {
        /// The dotted key, with list indexes: `upstreams[1].weight`.
        key: String,
        /// Where the value came from.
        origin: Option<Origin>,
        /// What is wrong with it. Secret values are masked.
        message: String,
    },
    /// A value the validator refused.
    Invalid {
        /// The dotted key the validator named.
        key: String,
        /// Where the value came from, when the key names one value.
        origin: Option<Origin>,
        /// The validator's message.
        message: String,
    },
    /// A custom provider failed.
    Provider {
        /// The provider's name.
        name: String,
        /// Its message.
        message: String,
    },
}

impl Problem {
    /// The dotted key the problem is about, for problems with a value.
    ///
    /// ```
    /// use sokkel_settings::Settings;
    ///
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { port: u16 }
    /// let error = Config::builder().no_env().load().unwrap_err();
    /// assert_eq!(error.problems()[0].key(), Some("port"));
    /// ```
    pub fn key(&self) -> Option<&str> {
        match self {
            Problem::Missing { key, .. }
            | Problem::Value { key, .. }
            | Problem::Invalid { key, .. } => Some(key),
            _ => None,
        }
    }

    /// Where the value came from, for problems with a value whose source is
    /// known.
    ///
    /// ```
    /// use sokkel_settings::{Origin, Settings};
    ///
    /// # #[derive(Debug, serde::Deserialize, Settings)]
    /// # #[settings(env_prefix = "APP_")]
    /// # struct Config { port: u16 }
    /// let error = Config::builder().env_vars([("APP_PORT", "x")]).load().unwrap_err();
    /// assert_eq!(error.problems()[0].origin(), Some(&Origin::Env { var: "APP_PORT".into() }));
    /// ```
    pub fn origin(&self) -> Option<&Origin> {
        match self {
            Problem::Value { origin, .. } | Problem::Invalid { origin, .. } => origin.as_ref(),
            _ => None,
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::Read { path, error } => write!(f, "cannot read {}: {error}", path.display()),
            Problem::NotFound { path, via: None } => {
                write!(f, "config file {} does not exist", path.display())
            }
            Problem::NotFound {
                path,
                via: Some(var),
            } => write!(
                f,
                "config file {} does not exist (named by {var})",
                path.display()
            ),
            Problem::UnknownFormat { path } => write!(
                f,
                "cannot tell the format of {}: name it .toml, .yaml or .yml",
                path.display()
            ),
            Problem::FormatDisabled { path, feature } => write!(
                f,
                "cannot read {}: the `{feature}` feature of sokkel-settings is off",
                path.display()
            ),
            Problem::Syntax {
                path,
                line,
                message,
            } => {
                match path {
                    Some(path) => write!(f, "{}", path.display())?,
                    None => f.write_str(".env contents")?,
                }
                if let Some(line) = line {
                    write!(f, ", line {line}")?;
                }
                write!(f, ": {message}")
            }
            Problem::Missing { key, env } => {
                write!(f, "{key}: missing; set it in a config file")?;
                if !env.is_empty() {
                    write!(f, " or with {}", env.join(" or "))?;
                }
                Ok(())
            }
            Problem::Value {
                key,
                origin,
                message,
            }
            | Problem::Invalid {
                key,
                origin,
                message,
            } => {
                if key.is_empty() {
                    f.write_str(message)?;
                } else {
                    write!(f, "{key}: {message}")?;
                }
                if let Some(origin) = origin {
                    write!(f, " ({origin})")?;
                }
                Ok(())
            }
            Problem::Provider { name, message } => write!(f, "{name}: {message}"),
        }
    }
}

/// Its message says what went wrong, and includes the read error of a
/// file. Thus it gives no `source`, which would be printed again.
/// [`Problem::Read`] keeps that error in its `error` field.
impl std::error::Error for Problem {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each cause, as an error report walks them: the error, then each
    /// `source` in turn.
    fn chain(error: &dyn std::error::Error) -> Vec<String> {
        let mut said = vec![error.to_string()];
        let mut next = error.source();
        while let Some(cause) = next {
            said.push(cause.to_string());
            next = cause.source();
        }
        said
    }

    #[test]
    fn a_report_names_each_cause_once() {
        let read = Error::new(vec![Problem::Read {
            path: "app.toml".into(),
            error: std::sync::Arc::new(std::io::Error::other("permission denied")),
        }]);
        assert_eq!(
            chain(&read),
            ["cannot load settings: cannot read app.toml: permission denied"]
        );
        let missing = Error::new(vec![Problem::Missing {
            key: "port".into(),
            env: vec![],
        }]);
        assert_eq!(chain(&missing).len(), 1);
    }

    #[test]
    fn one_problem_reads_as_one_line() {
        let error = Error::new(vec![Problem::Missing {
            key: "database.url".into(),
            env: vec!["APP_DATABASE__URL".into(), "DATABASE_URL".into()],
        }]);
        assert_eq!(
            error.to_string(),
            "cannot load settings: database.url: missing; set it in a config file \
             or with APP_DATABASE__URL or DATABASE_URL"
        );
    }

    #[test]
    fn several_problems_are_listed() {
        let error = Error::new(vec![
            Problem::Invalid {
                key: "port".into(),
                origin: Some(Origin::Env {
                    var: "APP_PORT".into(),
                }),
                message: "must be 1024 or above".into(),
            },
            Problem::Syntax {
                path: Some("app.toml".into()),
                line: Some(3),
                message: "expected `=`".into(),
            },
        ]);
        assert_eq!(
            error.to_string(),
            "cannot load settings, 2 problems:\n  \
             - port: must be 1024 or above (environment variable APP_PORT)\n  \
             - app.toml, line 3: expected `=`"
        );
    }
}
