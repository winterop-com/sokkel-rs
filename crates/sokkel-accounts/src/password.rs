//! Passwords: the rules that a new one must obey, and hashing with
//! argon2id under a [`HashingPolicy`].

use std::fmt;
use std::num::NonZeroUsize;

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use rand::Rng;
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
    /// Fewer characters than the rules require.
    #[error("A password is at least {min_chars} characters.")]
    TooShort {
        /// The fewest characters allowed.
        min_chars: usize,
    },
    /// More bytes than the rules allow. The hash of such a password would
    /// cost too much.
    #[error("A password is at most {max_bytes} bytes.")]
    TooLong {
        /// The most bytes allowed.
        max_bytes: usize,
    },
}

/// What a new password must be: at least a number of characters, and at
/// most a number of bytes.
///
/// Length is the one rule worth enforcing (NIST SP 800-63B). Rules about
/// kinds of characters make passwords harder to remember, not harder to
/// guess. The upper limit keeps the cost of a hash low enough to offer to
/// anyone. The default is 10 characters and 1024 bytes.
///
/// Rules apply to new passwords only. Sign-in checks a password against
/// its hash, whatever its length. Thus stricter rules lock no one out.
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

    /// `text`, as typed, as a [`Password`] if it obeys the rules.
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

/// A new password that obeys the rules, to give to the hasher.
///
/// [`PasswordRules::check`] makes it. It is never stored, and its `Debug`
/// does not show it. [`reveal`](Password::reveal) is the one way to read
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

/// The hash of a password failed. With the parameters that a
/// [`HashingPolicy`] allows, this does not occur in practice. It is still
/// an error and not a panic.
///
/// ```
/// use sokkel_accounts::HashError;
///
/// assert_eq!(HashError.to_string(), "hashing a password failed");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("hashing a password failed")]
pub struct HashError;

/// How passwords are hashed: argon2id's memory, passes and lanes, and how
/// many hashes the `postgres` flows run at the same time.
///
/// - **Memory** (KiB): what one hash fills. It makes guesses costly on
///   hardware built for them.
/// - **Passes**: how many times the memory is filled.
/// - **Lanes**: how many independent parts the memory is split into. This
///   crate computes them one after another. Thus more lanes add no speed,
///   only a parameter that an attacker could use.
/// - **The most at the same time**: each hash and each verification holds
///   its memory while it runs. Thus the `postgres` flows run at most this
///   many together and queue the rest. The default is as many as the
///   machine has threads, and at most 4 (256 MiB with the default memory).
///
/// The default is argon2id with 64 MiB, 3 passes and 1 lane. This is above
/// OWASP's minimum (19 MiB, 2 passes), which this crate used up to 0.4.1.
/// A hash then takes about 100 ms on a current machine, on purpose (under
/// 20 ms with the earlier default). The check of a password takes the same
/// time.
///
/// A hash records its own parameters, so hashes made with other parameters
/// continue to verify. [`needs_rehash`](HashingPolicy::needs_rehash) says
/// when one is weaker than the policy. Sign-in hashes such a password
/// again.
///
/// ```
/// use sokkel_accounts::HashingPolicy;
///
/// let policy = HashingPolicy::new(64 * 1024, 3, 1);
/// assert_eq!(policy, HashingPolicy::default());
///
/// let hash = policy.hash("correct horse")?;
/// assert!(hash.starts_with("$argon2id$v=19$m=65536,t=3,p=1$"));
/// # Ok::<(), sokkel_accounts::HashError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HashingPolicy {
    memory_kib: u32,
    passes: u32,
    lanes: u32,
    max_concurrent: Option<NonZeroUsize>,
}

/// The most hashes at once by default, whatever the machine's threads.
const DEFAULT_MAX_CONCURRENT: usize = 4;

impl HashingPolicy {
    /// Argon2id with `memory_kib` KiB of memory, `passes` passes and
    /// `lanes` lanes. The most hashes at the same time is the default.
    ///
    /// Values out of range change to what argon2 accepts: at least one
    /// pass, one to 2^24 - 1 lanes, and at least 8 KiB per lane.
    ///
    /// ```
    /// use sokkel_accounts::HashingPolicy;
    ///
    /// let policy = HashingPolicy::new(19 * 1024, 2, 1);
    /// assert_eq!((policy.memory_kib(), policy.passes(), policy.lanes()), (19456, 2, 1));
    ///
    /// let raised = HashingPolicy::new(0, 0, 0);
    /// assert_eq!((raised.memory_kib(), raised.passes(), raised.lanes()), (8, 1, 1));
    /// ```
    pub const fn new(memory_kib: u32, passes: u32, lanes: u32) -> HashingPolicy {
        let lanes = if lanes < argon2::Params::MIN_P_COST {
            argon2::Params::MIN_P_COST
        } else if lanes > argon2::Params::MAX_P_COST {
            argon2::Params::MAX_P_COST
        } else {
            lanes
        };
        let least_memory = 8 * lanes;
        HashingPolicy {
            memory_kib: if memory_kib < least_memory {
                least_memory
            } else {
                memory_kib
            },
            passes: if passes < argon2::Params::MIN_T_COST {
                argon2::Params::MIN_T_COST
            } else {
                passes
            },
            lanes,
            max_concurrent: None,
        }
    }

    /// The same, but the `postgres` flows run at most `max` hashes at the
    /// same time. The minimum is one: zero counts as one.
    ///
    /// ```
    /// use sokkel_accounts::HashingPolicy;
    ///
    /// let policy = HashingPolicy::default().with_max_concurrent(2);
    /// assert_eq!(policy.max_concurrent(), 2);
    /// assert_eq!(HashingPolicy::default().with_max_concurrent(0).max_concurrent(), 1);
    /// ```
    pub const fn with_max_concurrent(mut self, max: usize) -> HashingPolicy {
        self.max_concurrent = match NonZeroUsize::new(max) {
            Some(max) => Some(max),
            None => Some(NonZeroUsize::MIN),
        };
        self
    }

    /// The memory one hash fills, in KiB.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::HashingPolicy::default().memory_kib(), 64 * 1024);
    /// ```
    pub const fn memory_kib(&self) -> u32 {
        self.memory_kib
    }

    /// How many passes over the memory.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::HashingPolicy::default().passes(), 3);
    /// ```
    pub const fn passes(&self) -> u32 {
        self.passes
    }

    /// How many lanes the memory is split into.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::HashingPolicy::default().lanes(), 1);
    /// ```
    pub const fn lanes(&self) -> u32 {
        self.lanes
    }

    /// How many hashes the `postgres` flows run at the same time. If it is
    /// not set, it is the machine's threads
    /// (`std::thread::available_parallelism`), at most 4.
    ///
    /// ```
    /// use sokkel_accounts::HashingPolicy;
    ///
    /// let default = HashingPolicy::default().max_concurrent();
    /// assert!((1..=4).contains(&default));
    /// assert_eq!(HashingPolicy::default().with_max_concurrent(8).max_concurrent(), 8);
    /// ```
    pub fn max_concurrent(&self) -> usize {
        match self.max_concurrent {
            Some(max) => max.get(),
            None => std::thread::available_parallelism()
                .map_or(1, NonZeroUsize::get)
                .min(DEFAULT_MAX_CONCURRENT),
        }
    }

    /// The hash to store for `password`: argon2id with this policy's
    /// parameters and a random 16-byte salt. It is a PHC string
    /// (`$argon2id$v=19$m=65536,t=3,p=1$<salt>$<hash>`).
    ///
    /// It hashes any text that it gets. Check a new password with
    /// [`PasswordRules::check`] first, and pass [`Password::reveal`].
    ///
    /// It takes time and fills the policy's memory, on purpose. In an
    /// async program, run it off the threads that serve requests
    /// (`tokio::task::spawn_blocking`). The `postgres` flows do so, at
    /// most [`max_concurrent`](HashingPolicy::max_concurrent) at the same
    /// time.
    ///
    /// ```
    /// use sokkel_accounts::{HashingPolicy, PasswordRules, verify_password};
    ///
    /// let policy = HashingPolicy::new(8 * 1024, 1, 1); // small, for the example
    /// let password = PasswordRules::default().check("correct horse")?;
    /// let hash = policy.hash(password.reveal())?;
    /// assert!(hash.starts_with("$argon2id$v=19$m=8192,t=1,p=1$"));
    /// assert!(verify_password("correct horse", &hash));
    /// assert_ne!(hash, policy.hash(password.reveal())?, "a new salt each time");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn hash(&self, password: &str) -> Result<String, HashError> {
        let mut salt = [0u8; 16];
        rand::rng().fill_bytes(&mut salt);
        self.argon2()?
            .hash_password_with_salt(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|_| HashError)
    }

    /// Whether `hash` is weaker than this policy. If so, hash the password
    /// again after it verifies. A hash is weaker if it is not argon2id
    /// version 19, or has less memory or fewer passes than the policy. A
    /// hash that cannot be read also gives true.
    ///
    /// A hash with more memory or more passes than the policy is not
    /// weaker, and is kept. A lower policy saves work on new hashes but
    /// does not weaken stored ones. Lanes do not count. This crate
    /// computes them one after another, so they do not change the cost of
    /// a guess.
    ///
    /// ```
    /// use sokkel_accounts::HashingPolicy;
    ///
    /// let small = HashingPolicy::new(8 * 1024, 1, 1);
    /// let hash = small.hash("correct horse")?;
    /// assert!(!small.needs_rehash(&hash));
    /// assert!(HashingPolicy::new(16 * 1024, 1, 1).needs_rehash(&hash), "less memory");
    /// assert!(HashingPolicy::new(8 * 1024, 2, 1).needs_rehash(&hash), "fewer passes");
    /// assert!(!HashingPolicy::new(4 * 1024, 1, 1).needs_rehash(&hash), "stronger is kept");
    /// assert!(small.needs_rehash("not a hash"));
    /// # Ok::<(), sokkel_accounts::HashError>(())
    /// ```
    pub fn needs_rehash(&self, hash: &str) -> bool {
        let Ok(hash) = PasswordHash::new(hash) else {
            return true;
        };
        if hash.algorithm != argon2::Algorithm::Argon2id.ident()
            || hash.version != Some(argon2::Version::V0x13.into())
        {
            return true;
        }
        match argon2::Params::try_from(&hash) {
            Ok(made_with) => {
                made_with.m_cost() < self.memory_kib || made_with.t_cost() < self.passes
            }
            Err(_) => true,
        }
    }

    /// [`verify_password`] when there is a hash. If there is none, it does
    /// the same work as a hash under this policy, and gives false.
    ///
    /// It is for sign-in. An email with no account then takes as long to
    /// refuse as a wrong password whose hash was made under this policy.
    /// Thus timing does not tell which emails have accounts. A hash made
    /// under other parameters takes as long as those take, until the next
    /// sign-in hashes the password again.
    ///
    /// ```
    /// use sokkel_accounts::HashingPolicy;
    ///
    /// let policy = HashingPolicy::new(8 * 1024, 1, 1);
    /// let hash = policy.hash("correct horse")?;
    /// assert!(policy.verify_or_dummy("correct horse", Some(&hash)));
    /// assert!(!policy.verify_or_dummy("correct horse", None));
    /// # Ok::<(), sokkel_accounts::HashError>(())
    /// ```
    pub fn verify_or_dummy(&self, candidate: &str, hash: Option<&str>) -> bool {
        match hash {
            Some(hash) => verify_password(candidate, hash),
            None => {
                // Hashing costs what verifying a hash of these parameters
                // does: the same argon2 work, then a comparison.
                let _ = self.hash(candidate);
                false
            }
        }
    }

    /// The hasher for this policy.
    fn argon2(&self) -> Result<Argon2<'static>, HashError> {
        let params = argon2::Params::new(self.memory_kib, self.passes, self.lanes, None)
            .map_err(|_| HashError)?;
        Ok(Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            params,
        ))
    }
}

impl Default for HashingPolicy {
    fn default() -> HashingPolicy {
        HashingPolicy::new(64 * 1024, 3, 1)
    }
}

/// The hash to store for `password`, under the default [`HashingPolicy`]
/// (argon2id, 64 MiB, 3 passes, 1 lane): [`HashingPolicy::hash`].
///
/// ```
/// use sokkel_accounts::{PasswordRules, hash_password, verify_password};
///
/// let password = PasswordRules::default().check("correct horse")?;
/// let hash = hash_password(password.reveal())?;
/// assert!(hash.starts_with("$argon2id$v=19$m=65536,t=3,p=1$"));
/// assert!(verify_password("correct horse", &hash));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn hash_password(password: &str) -> Result<String, HashError> {
    HashingPolicy::default().hash(password)
}

/// Whether `candidate` is the password that `hash` was made from.
///
/// `hash` is a PHC string, and its own algorithm and parameters are used.
/// Thus a hash made under any [`HashingPolicy`], or by an older version of
/// this crate, still verifies. A hash that cannot be read is a mismatch.
///
/// The comparison of the computed hash takes the same time for a match and
/// a mismatch. The function is as slow as a hash with the parameters of
/// `hash`.
///
/// ```
/// use sokkel_accounts::{HashingPolicy, verify_password};
///
/// let hash = HashingPolicy::new(8 * 1024, 1, 1).hash("correct horse")?;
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

/// [`HashingPolicy::verify_or_dummy`] under the default policy.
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
    HashingPolicy::default().verify_or_dummy(candidate, hash)
}

/// [`HashingPolicy::needs_rehash`] under the default policy. It is true
/// for a hash made with less than 64 MiB or fewer than 3 passes. This
/// includes a hash that this crate made up to 0.4.1 (19 MiB, 2 passes).
///
/// ```
/// use sokkel_accounts::{hash_password, needs_rehash};
///
/// let hash = hash_password("correct horse")?;
/// assert!(!needs_rehash(&hash));
/// // Made with the earlier default, 19 MiB and two passes.
/// assert!(needs_rehash("$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$H6QEMgkaVR0aJwgkZB2l2A"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn needs_rehash(hash: &str) -> bool {
    HashingPolicy::default().needs_rehash(hash)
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

    /// The earlier default, what this crate hashed with up to 0.4.1.
    const EARLIER: HashingPolicy = HashingPolicy::new(19 * 1024, 2, 1);

    /// A small policy, to keep the tests fast.
    const SMALL: HashingPolicy = HashingPolicy::new(8 * 1024, 1, 1);

    #[test]
    fn the_default_is_argon2id_with_64_mib_and_three_passes() {
        let policy = HashingPolicy::default();
        assert_eq!(
            (policy.memory_kib(), policy.passes(), policy.lanes()),
            (65536, 3, 1)
        );
        assert!((1..=DEFAULT_MAX_CONCURRENT).contains(&policy.max_concurrent()));
        let hash = hash_password("correct horse").unwrap();
        assert!(hash.starts_with("$argon2id$v=19$m=65536,t=3,p=1$"));
        assert!(verify_password("correct horse", &hash));
        assert!(!needs_rehash(&hash));
    }

    /// A hash made by the code this crate was extracted from (the argon2
    /// crate's defaults), which must keep verifying: stored hashes outlive
    /// the code that made them. It is weaker than the default now.
    #[test]
    fn an_existing_argon2_hash_verifies_and_asks_for_a_rehash() {
        let earlier = Argon2::default()
            .hash_password_with_salt(b"correct horse", b"sixteen byte salt")
            .unwrap()
            .to_string();
        assert!(earlier.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(verify_password("correct horse", &earlier));
        assert!(needs_rehash(&earlier));
        assert!(!EARLIER.needs_rehash(&earlier));
    }

    /// A hash kept from an earlier version: it verifies for as long as
    /// this crate exists, and the default policy asks for it again.
    #[test]
    fn a_stored_hash_keeps_verifying() {
        let stored = "$argon2id$v=19$m=19456,t=2,p=1$5gxuw2tiUr7SFyOj6eVsJA$TdM6LP+ZfCJ2Z6QsG6XfhAjYjXtqvsJkXA557WE6OIw";
        assert!(verify_password("correct horse battery", stored));
        assert!(!verify_password("correct horse batterY", stored));
        assert!(needs_rehash(stored));
        assert!(!EARLIER.needs_rehash(stored));
    }

    #[test]
    fn weaker_hashes_ask_for_a_rehash_and_stronger_ones_do_not() {
        let hash = HashingPolicy::new(16 * 1024, 2, 1)
            .hash("correct horse")
            .unwrap();
        assert!(verify_password("correct horse", &hash));
        assert!(!HashingPolicy::new(16 * 1024, 2, 1).needs_rehash(&hash));
        assert!(HashingPolicy::new(17 * 1024, 2, 1).needs_rehash(&hash));
        assert!(HashingPolicy::new(16 * 1024, 3, 1).needs_rehash(&hash));
        assert!(!SMALL.needs_rehash(&hash), "more memory and passes");
        assert!(
            !HashingPolicy::new(16 * 1024, 2, 2).needs_rehash(&hash),
            "lanes do not count"
        );
        assert!(SMALL.needs_rehash("garbage"));
    }

    #[test]
    fn other_algorithms_ask_for_a_rehash() {
        let params = argon2::Params::new(64 * 1024, 3, 1, None).unwrap();
        for (algorithm, version) in [
            (argon2::Algorithm::Argon2i, argon2::Version::V0x13),
            (argon2::Algorithm::Argon2id, argon2::Version::V0x10),
        ] {
            let hash = Argon2::new(algorithm, version, params.clone())
                .hash_password_with_salt(b"correct horse", b"sixteen byte salt")
                .unwrap()
                .to_string();
            assert!(verify_password("correct horse", &hash));
            assert!(SMALL.needs_rehash(&hash), "{hash}");
        }
    }

    #[test]
    fn out_of_range_parameters_are_raised() {
        let policy = HashingPolicy::new(10, 0, 4);
        assert_eq!(
            (policy.memory_kib(), policy.passes(), policy.lanes()),
            (32, 1, 4)
        );
        assert!(policy.hash("correct horse").is_ok());
        assert_eq!(HashingPolicy::new(8, 1, u32::MAX).lanes(), 0xFF_FFFF);
        assert_eq!(SMALL.with_max_concurrent(0).max_concurrent(), 1);
        assert_eq!(SMALL.with_max_concurrent(3).max_concurrent(), 3);
    }

    #[test]
    fn no_account_is_a_mismatch() {
        assert!(!SMALL.verify_or_dummy("anything", None));
        let hash = SMALL.hash("anything").unwrap();
        assert!(SMALL.verify_or_dummy("anything", Some(&hash)));
        assert!(!verify_password_or_dummy("anything", None));
    }
}
