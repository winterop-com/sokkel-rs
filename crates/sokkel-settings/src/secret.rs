//! A value that never shows itself by accident.

use std::fmt;

use serde::{Deserialize, Deserializer};

/// A setting that must not get into logs. `Debug` and `Display` print
/// `[redacted]`, and only [`Secret::expose`] gives the value.
///
/// It deserializes like the type that it wraps. It does not implement
/// `Serialize`, so a serialized settings struct cannot contain the value
/// by accident. Fields of this type are also masked in the
/// [`Explanation`](crate::Explanation) and in error messages.
///
/// ```
/// use sokkel_settings::Secret;
///
/// let password = Secret::new(String::from("hunter2"));
/// assert_eq!(format!("{password}"), "[redacted]");
/// assert_eq!(format!("{password:?}"), "Secret([redacted])");
/// assert_eq!(password.expose(), "hunter2");
/// ```
///
/// As a setting, it loads from any source like the type that it wraps. It
/// stays masked in listings and errors:
///
/// ```
/// use sokkel_settings::{Secret, Settings};
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_")]
/// struct Config {
///     api_key: Secret<String>,
///     pin: Option<Secret<u16>>,
/// }
///
/// let config = Config::builder().env_vars([("APP_API_KEY", "s3cr3t")]).load()?;
/// assert_eq!(config.api_key.expose(), "s3cr3t");
/// assert!(config.pin.is_none());
/// assert_eq!(
///     format!("{config:?}"),
///     "Config { api_key: Secret([redacted]), pin: None }"
/// );
///
/// // A bad value is reported without the value itself.
/// let error = Config::builder()
///     .env_vars([("APP_API_KEY", "k"), ("APP_PIN", "open-sesame")])
///     .load()
///     .unwrap_err();
/// assert_eq!(
///     error.to_string(),
///     "cannot load settings: pin: invalid value: a string, expected u16 (environment variable APP_PIN)"
/// );
/// # Ok::<(), sokkel_settings::Error>(())
/// ```
#[derive(Clone, Default)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    /// Wraps a value.
    ///
    /// ```
    /// use sokkel_settings::Secret;
    ///
    /// let token = Secret::new("t0k3n");
    /// assert_eq!(token.to_string(), "[redacted]");
    /// ```
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// The value. It can leak from the place where you call this, so name
    /// that place well.
    ///
    /// ```
    /// use sokkel_settings::Secret;
    ///
    /// let password = Secret::new(String::from("hunter2"));
    /// let header = format!("Basic {}", password.expose());
    /// assert_eq!(header, "Basic hunter2");
    /// ```
    pub fn expose(&self) -> &T {
        &self.0
    }

    /// Unwraps the value.
    ///
    /// ```
    /// use sokkel_settings::Secret;
    ///
    /// let password: String = Secret::new(String::from("hunter2")).into_inner();
    /// assert_eq!(password, "hunter2");
    /// ```
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Secret<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

impl<T> fmt::Display for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Secret<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self)
    }
}
