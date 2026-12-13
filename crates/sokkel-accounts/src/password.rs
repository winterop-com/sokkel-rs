//! Passwords: the rules a new one must meet, and hashing with argon2id.

use std::fmt;
use std::sync::LazyLock;

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use rand::RngCore;
use thiserror::Error;

/// A new password breaks the [`PasswordRules`].
///
/// ```
/// use sokkel_accounts::{PasswordError, PasswordRules};
///
/// let rules = PasswordRules::new(10, 1024);
/// assert_eq!(rules.check("short").unwrap_err(), PasswordError::TooShort { min_chars: 10 });
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PasswordError {
    /// Fewer characters than the rules ask for.
    #[error("A password is at least {min_chars} characters.")]
    TooShort {
        /// The fewest characters allowed.
        min_chars: usize,
    },
    /// More bytes than the rules allow, which would make hashing it costly.
    #[error("A password is at most {max_bytes} bytes.")]
    TooLong {
        /// The most bytes allowed.
        max_bytes: usize,
    },
}

/// What a new password must be: at least so many characters, and at
/// most so many bytes.
///
/// Length is the one rule worth enforcing (NIST SP 800-63B): rules about
/// kinds of characters make passwords harder to remember, not to guess.
/// The upper bound keeps hashing cheap enough to offer to anyone. The
/// default is 10 characters and 1024 bytes.
///
/// Rules apply to new passwords only. Signing in checks a password against
/// its hash whatever its length, so tightening the rules locks no one out.
///
/// ```
/// use sokkel_accounts::PasswordRules;
///
/// let rules = PasswordRules::default();
/// assert_eq!((rules.min_chars(), rules.max_bytes()), (10, 1024));
/// assert!(rules.check("correct horse battery").is_ok());
/// assert!(rules.check("too short").is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PasswordRules {
    min_chars: usize,
    max_bytes: usize,
}

impl PasswordRules {
    /// At least `min_chars` characters (Unicode scalar values, so `ø`
    /// counts once) and at most `max_bytes` bytes of UTF-8.
    ///
    /// ```
    /// use sokkel_accounts::PasswordRules;
    ///
    /// let rules = PasswordRules::new(12, 256);
    /// assert!(rules.check("øøøøøøøøøøøø").is_ok()); // 12 characters, 24 bytes
    /// ```
    pub const fn new(min_chars: usize, max_bytes: usize) -> PasswordRules {
        PasswordRules {
            min_chars,
            max_bytes,
        }
    }

    /// The fewest characters allowed.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::PasswordRules::new(8, 64).min_chars(), 8);
    /// ```
    pub const fn min_chars(&self) -> usize {
        self.min_chars
    }

    /// The most bytes allowed.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::PasswordRules::new(8, 64).max_bytes(), 64);
    /// ```
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// `text`, as typed, as a [`Password`] if it keeps the rules.
    ///
    /// ```
    /// use sokkel_accounts::{PasswordError, PasswordRules};
    ///
    /// let rules = PasswordRules::new(10, 16);
    /// assert_eq!(rules.check("long enough!")?.reveal(), "long enough!");
    /// assert_eq!(
    ///     rules.check("far too long for these rules").unwrap_err(),
    ///     PasswordError::TooLong { max_bytes: 16 },
    /// );
    /// # Ok::<(), PasswordError>(())
    /// ```
    pub fn check(&self, text: &str) -> Result<Password, PasswordError> {
        if text.len() > self.max_bytes {
            return Err(PasswordError::TooLong {
                max_bytes: self.max_bytes,
            });
        }
        if text.chars().count() < self.min_chars {
            return Err(PasswordError::TooShort {
                min_chars: self.min_chars,
            });
        }
        Ok(Password(text.to_owned()))
    }
}

impl Default for PasswordRules {
    fn default() -> PasswordRules {
        PasswordRules::new(10, 1024)
    }
}

/// A new password that keeps the rules, on its way to the hasher.
///
/// Made by [`PasswordRules::check`]. It is never stored, and its `Debug`
/// does not show it; [`reveal`](Password::reveal) is the one way to read
/// it, for the hasher.
///
/// ```
/// use sokkel_accounts::PasswordRules;
///
/// let password = PasswordRules::default().check("correct horse")?;
/// assert_eq!(format!("{password:?}"), "Password(hidden)");
/// # Ok::<(), sokkel_accounts::PasswordError>(())
/// ```
#[derive(Clone)]
pub struct Password(String);

impl Password {
    /// The password as typed.
    ///
    /// ```
    /// use sokkel_accounts::PasswordRules;
    ///
    /// assert_eq!(PasswordRules::default().check("correct horse")?.reveal(), "correct horse");
    /// # Ok::<(), sokkel_accounts::PasswordError>(())
    /// ```
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(hidden)")
    }
}

/// Hashing a password failed. With the fixed parameters this crate uses
/// it does not happen in practice; it is an error rather than a panic all
/// the same.
///
/// ```
/// use sokkel_accounts::HashError;
///
/// assert_eq!(HashError.to_string(), "hashing a password failed");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("hashing a password failed")]
pub struct HashError;

/// The hash to store for `password`: argon2id with a random 16-byte salt,
/// as a PHC string (`$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>`).
///
/// It hashes whatever it is given: check a new password with
/// [`PasswordRules::check`] first, and pass [`Password::reveal`].
///
/// The parameters are the `argon2` crate's defaults, the minimum OWASP
/// recommends: 19 MiB of memory, two passes, one lane. Hashing takes tens
/// of milliseconds on purpose, so in an async program run it off the
/// threads that serve requests (`tokio::task::spawn_blocking`); the
/// `postgres` flows do.
///
/// ```
/// use sokkel_accounts::{PasswordRules, hash_password, verify_password};
///
/// let password = PasswordRules::default().check("correct horse")?;
/// let hash = hash_password(password.reveal())?;
/// assert!(hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
/// assert!(verify_password("correct horse", &hash));
/// assert_ne!(hash, hash_password(password.reveal())?, "a new salt each time");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn hash_password(password: &str) -> Result<String, HashError> {
    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let salt = SaltString::encode_b64(&salt).map_err(|_| HashError)?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| HashError)
}

/// Whether `candidate` is the password `hash` was made from.
///
/// `hash` is a PHC string; its own algorithm and parameters are used, so a
/// hash made with other argon2 parameters, or an older version of this
/// crate, still verifies. A hash that does not read is a mismatch. The
/// comparison of the computed hash takes as long whether or not it
/// matches. As slow as hashing: see [`hash_password`].
///
/// ```
/// use sokkel_accounts::{hash_password, verify_password};
///
/// let hash = hash_password("correct horse")?;
/// assert!(verify_password("correct horse", &hash));
/// assert!(!verify_password("wrong horse", &hash));
/// assert!(!verify_password("correct horse", "not a hash"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn verify_password(candidate: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|hash| {
        Argon2::default()
            .verify_password(candidate.as_bytes(), &hash)
            .is_ok()
    })
}

/// A hash of no one's password, made once, for [`verify_password_or_dummy`].
static DUMMY: LazyLock<Option<String>> = LazyLock::new(|| {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let text: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    hash_password(&text).ok()
});

/// [`verify_password`] when there is a hash, and otherwise the same work
/// against a hash of no one's password, returning false.
///
/// For signing in: an email with no account then takes as long to refuse
/// as a wrong password for one that has, so timing does not tell which
/// emails have accounts.
///
/// ```
/// use sokkel_accounts::{hash_password, verify_password_or_dummy};
///
/// let hash = hash_password("correct horse")?;
/// assert!(verify_password_or_dummy("correct horse", Some(&hash)));
/// assert!(!verify_password_or_dummy("correct horse", None));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn verify_password_or_dummy(candidate: &str, hash: Option<&str>) -> bool {
    match hash {
        Some(hash) => verify_password(candidate, hash),
        None => {
            if let Some(dummy) = DUMMY.as_deref() {
                let _ = verify_password(candidate, dummy);
            }
            false
        }
    }
}

/// Whether `hash` was made with other parameters than [`hash_password`]
/// uses now, so it is worth hashing the password again after it verifies.
/// A hash that does not read needs it too.
///
/// ```
/// use sokkel_accounts::{hash_password, needs_rehash};
///
/// let hash = hash_password("correct horse")?;
/// assert!(!needs_rehash(&hash));
/// // The same password hashed with one pass instead of two.
/// assert!(needs_rehash("$argon2id$v=19$m=19456,t=1,p=1$c29tZXNhbHQ$H6QEMgkaVR0aJwgkZB2l2A"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn needs_rehash(hash: &str) -> bool {
    let Ok(hash) = PasswordHash::new(hash) else {
        return true;
    };
    let current = argon2::Params::default();
    let made_with = argon2::Params::try_from(&hash);
    hash.algorithm != argon2::Algorithm::Argon2id.ident()
        || hash.version != Some(argon2::Version::V0x13.into())
        || made_with.is_err()
        || made_with.is_ok_and(|p| {
            (p.m_cost(), p.t_cost(), p.p_cost())
                != (current.m_cost(), current.t_cost(), current.p_cost())
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_password_is_ten_characters_and_never_printed() {
        let rules = PasswordRules::default();
        assert_eq!(
            rules.check("short").unwrap_err(),
            PasswordError::TooShort { min_chars: 10 }
        );
        let p = rules.check("long enough!").unwrap();
        assert_eq!(p.reveal(), "long enough!");
        assert_eq!(format!("{p:?}"), "Password(hidden)");
    }

    #[test]
    fn characters_are_counted_and_bytes_are_bounded() {
        let rules = PasswordRules::default();
        assert!(rules.check(&"ø".repeat(10)).is_ok());
        assert!(rules.check(&"ø".repeat(9)).is_err());
        assert!(rules.check(&"x".repeat(1024)).is_ok());
        assert_eq!(
            rules.check(&"x".repeat(1025)).unwrap_err(),
            PasswordError::TooLong { max_bytes: 1024 }
        );
    }

    /// A hash made by the code this crate was extracted from, which must
    /// keep verifying: stored hashes outlive the code that made them.
    #[test]
    fn an_existing_argon2_hash_verifies() {
        let hash = hash_password("correct horse").unwrap();
        let parsed = PasswordHash::new(&hash).unwrap();
        let earlier = Argon2::default()
            .hash_password(b"correct horse", parsed.salt.unwrap())
            .unwrap()
            .to_string();
        assert_eq!(earlier, hash);
        assert!(verify_password("correct horse", &earlier));
        assert!(!needs_rehash(&earlier));
    }

    /// A hash kept from an earlier version: it verifies for as long as
    /// this crate exists.
    #[test]
    fn a_stored_hash_keeps_verifying() {
        let stored = "$argon2id$v=19$m=19456,t=2,p=1$5gxuw2tiUr7SFyOj6eVsJA$TdM6LP+ZfCJ2Z6QsG6XfhAjYjXtqvsJkXA557WE6OIw";
        assert!(verify_password("correct horse battery", stored));
        assert!(!verify_password("correct horse batterY", stored));
        assert!(!needs_rehash(stored));
    }

    #[test]
    fn other_parameters_still_verify_and_ask_for_a_rehash() {
        let params = argon2::Params::new(8 * 1024, 1, 1, None).unwrap();
        let weak = Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
        let salt = SaltString::encode_b64(b"sixteen byte salt").unwrap();
        let hash = weak
            .hash_password(b"correct horse", &salt)
            .unwrap()
            .to_string();
        assert!(verify_password("correct horse", &hash));
        assert!(needs_rehash(&hash));
        assert!(needs_rehash("garbage"));
    }

    #[test]
    fn no_account_is_a_mismatch() {
        assert!(!verify_password_or_dummy("anything", None));
    }
}
