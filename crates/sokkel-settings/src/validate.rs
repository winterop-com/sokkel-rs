//! Checks run on the loaded settings.

/// The problems a validator found, each tied to a key.
///
/// A validator named with `#[settings(validate = path)]` returns these; the
/// loader adds where each key's value came from and reports them all.
///
/// ```
/// use sokkel_settings::Violations;
///
/// fn check(port: u16, workers: u8) -> Result<(), Violations> {
///     let mut v = Violations::new();
///     if port < 1024 {
///         v.add("port", "must be 1024 or above");
///     }
///     v.check(workers > 0, "workers", "must be at least 1");
///     v.into_result()
/// }
///
/// let errors = check(80, 0).unwrap_err();
/// assert_eq!(errors.len(), 2);
/// assert_eq!(errors.iter().next().unwrap().key, "port");
/// ```
///
/// On a settings struct, the loader reports each violation with where the
/// value came from. A nested struct's validator runs too, its keys put
/// under the field's:
///
/// ```
/// use sokkel_settings::{Settings, Violations};
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(env_prefix = "APP_", validate = Config::check)]
/// struct Config {
///     #[setting(default = 8080)]
///     port: u16,
///     #[setting(nested)]
///     database: Database,
/// }
///
/// impl Config {
///     fn check(&self) -> Result<(), Violations> {
///         let mut v = Violations::new();
///         v.check(self.port >= 1024, "port", "must be 1024 or above");
///         v.into_result()
///     }
/// }
///
/// #[derive(Debug, serde::Deserialize, Settings)]
/// #[settings(validate = Database::check)]
/// struct Database {
///     #[setting(default = 5)]
///     pool: u32,
/// }
///
/// impl Database {
///     fn check(&self) -> Result<(), Violations> {
///         let mut v = Violations::new();
///         v.check(self.pool > 0, "pool", "must be at least 1");
///         v.into_result()
///     }
/// }
///
/// let error = Config::builder()
///     .env_vars([("APP_PORT", "80"), ("APP_DATABASE__POOL", "0")])
///     .load()
///     .unwrap_err();
/// assert_eq!(
///     error.to_string(),
///     "cannot load settings, 2 problems:\n\
///      \x20 - database.pool: must be at least 1 (environment variable APP_DATABASE__POOL)\n\
///      \x20 - port: must be 1024 or above (environment variable APP_PORT)"
/// );
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Violations(Vec<Violation>);

/// One problem a validator found.
///
/// ```
/// use sokkel_settings::Violations;
///
/// let mut v = Violations::new();
/// v.add("database.pool", "must be at least 1");
/// let violation = v.iter().next().unwrap();
/// assert_eq!(violation.key, "database.pool");
/// assert_eq!(violation.message, "must be at least 1");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The dotted key the problem is about, such as `database.pool_size`.
    pub key: String,
    /// What is wrong, as a sentence fragment: `must be at least 1`.
    pub message: String,
}

impl Violations {
    /// No problems yet.
    ///
    /// ```
    /// use sokkel_settings::Violations;
    ///
    /// assert!(Violations::new().is_empty());
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a problem with `key`.
    ///
    /// The message is shown as written, also for a secret setting: it
    /// should say what is wrong without repeating the value.
    ///
    /// ```
    /// use sokkel_settings::Violations;
    ///
    /// let mut v = Violations::new();
    /// v.add("tls.cert", "is set but tls.key is not");
    /// assert_eq!(v.len(), 1);
    /// ```
    pub fn add(&mut self, key: impl Into<String>, message: impl Into<String>) {
        self.0.push(Violation {
            key: key.into(),
            message: message.into(),
        });
    }

    /// Records a problem with `key` unless `ok` holds.
    ///
    /// ```
    /// use sokkel_settings::Violations;
    ///
    /// let workers = 0;
    /// let mut v = Violations::new();
    /// v.check(workers > 0, "workers", "must be at least 1");
    /// v.check(workers < 64, "workers", "must be below 64");
    /// assert_eq!(v.len(), 1);
    /// ```
    pub fn check(&mut self, ok: bool, key: impl Into<String>, message: impl Into<String>) {
        if !ok {
            self.add(key, message);
        }
    }

    /// Whether there are none.
    ///
    /// ```
    /// use sokkel_settings::Violations;
    ///
    /// let mut v = Violations::new();
    /// assert!(v.is_empty());
    /// v.add("port", "must not be 0");
    /// assert!(!v.is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many there are.
    ///
    /// ```
    /// use sokkel_settings::Violations;
    ///
    /// let mut v = Violations::new();
    /// v.add("a", "is wrong");
    /// v.add("b", "is wrong too");
    /// assert_eq!(v.len(), 2);
    /// ```
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The problems, in the order found.
    ///
    /// ```
    /// use sokkel_settings::Violations;
    ///
    /// let mut v = Violations::new();
    /// v.add("port", "must not be 0");
    /// v.add("host", "must not be empty");
    /// let keys: Vec<&str> = v.iter().map(|violation| violation.key.as_str()).collect();
    /// assert_eq!(keys, ["port", "host"]);
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = &Violation> {
        self.0.iter()
    }

    /// Adds another set's problems, their keys put under `prefix`. The
    /// derive does this for nested structs; a hand-written validator can do
    /// it for a helper that checks a part of the settings.
    ///
    /// ```
    /// use sokkel_settings::Violations;
    ///
    /// fn check_tls(cert: Option<&str>, key: Option<&str>) -> Violations {
    ///     let mut v = Violations::new();
    ///     v.check(cert.is_some() == key.is_some(), "key", "must be set with cert");
    ///     v
    /// }
    ///
    /// let mut v = Violations::new();
    /// v.extend_nested("tls", check_tls(Some("cert.pem"), None));
    /// assert_eq!(v.iter().next().unwrap().key, "tls.key");
    /// ```
    pub fn extend_nested(&mut self, prefix: &str, other: Violations) {
        for violation in other.0 {
            let key = if violation.key.is_empty() {
                prefix.to_owned()
            } else {
                format!("{prefix}.{}", violation.key)
            };
            self.0.push(Violation {
                key,
                message: violation.message,
            });
        }
    }

    /// `Ok` when there are none, the problems otherwise: the end of a
    /// validator.
    ///
    /// ```
    /// use sokkel_settings::Violations;
    ///
    /// assert!(Violations::new().into_result().is_ok());
    ///
    /// let mut v = Violations::new();
    /// v.add("port", "must not be 0");
    /// assert_eq!(v.into_result().unwrap_err().len(), 1);
    /// ```
    pub fn into_result(self) -> Result<(), Violations> {
        if self.is_empty() { Ok(()) } else { Err(self) }
    }
}

impl Extend<Violation> for Violations {
    fn extend<I: IntoIterator<Item = Violation>>(&mut self, iter: I) {
        self.0.extend(iter);
    }
}

impl IntoIterator for Violations {
    type Item = Violation;
    type IntoIter = std::vec::IntoIter<Violation>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}
