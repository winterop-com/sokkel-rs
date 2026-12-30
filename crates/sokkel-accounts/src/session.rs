//! Sessions: opaque random tokens and how long a session lasts. Storage
//! keeps only a hash of a token.

use std::fmt;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use rand::Rng;
use sha2::{Digest, Sha256};

/// A session's token: 32 random bytes as 64 lowercase hexadecimal
/// characters. The client sends it with each request.
///
/// The client gets it once, when the session opens. It is never stored:
/// storage keeps its [`TokenHash`]. Its `Debug` does not show it, and it
/// has no `Display`. Thus it does not get into a log by accident.
///
/// ```
/// use sokkel_accounts::SessionToken;
///
/// let token = SessionToken::generate();
/// assert_eq!(token.as_str().len(), 64);
/// assert_eq!(format!("{token:?}"), "SessionToken(hidden)");
///
/// // A token a request presents is read with `from`, and found by its hash.
/// let presented = SessionToken::from(token.as_str());
/// assert_eq!(presented.hash(), token.hash());
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken(String);

impl SessionToken {
    /// How many random bytes a token holds: 256 bits, too many to guess.
    ///
    /// ```
    /// use sokkel_accounts::SessionToken;
    ///
    /// assert_eq!(SessionToken::generate().as_str().len(), 2 * SessionToken::BYTES);
    /// ```
    pub const BYTES: usize = 32;

    /// A new token, from the operating system's randomness through a
    /// cryptographic generator (`rand::rng`, ChaCha12 reseeded from the
    /// operating system).
    ///
    /// ```
    /// use sokkel_accounts::SessionToken;
    ///
    /// assert_ne!(SessionToken::generate(), SessionToken::generate());
    /// ```
    pub fn generate() -> SessionToken {
        let mut bytes = [0u8; SessionToken::BYTES];
        rand::rng().fill_bytes(&mut bytes);
        SessionToken(hex(&bytes))
    }

    /// The token as text, to send to the client.
    ///
    /// ```
    /// use sokkel_accounts::SessionToken;
    ///
    /// let token = SessionToken::generate();
    /// assert!(token.as_str().chars().all(|c| c.is_ascii_hexdigit()));
    /// ```
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The token as owned text.
    ///
    /// ```
    /// use sokkel_accounts::SessionToken;
    ///
    /// let text: String = SessionToken::from("abc").into_string();
    /// assert_eq!(text, "abc");
    /// ```
    pub fn into_string(self) -> String {
        self.0
    }

    /// What storage keeps of the token: [`TokenHash::of`] its text.
    ///
    /// ```
    /// use sokkel_accounts::{SessionToken, TokenHash};
    ///
    /// let token = SessionToken::generate();
    /// assert_eq!(token.hash(), TokenHash::of(token.as_str()));
    /// ```
    pub fn hash(&self) -> TokenHash {
        TokenHash::of(&self.0)
    }
}

impl From<String> for SessionToken {
    fn from(token: String) -> SessionToken {
        SessionToken(token)
    }
}

impl From<&str> for SessionToken {
    fn from(token: &str) -> SessionToken {
        SessionToken(token.to_owned())
    }
}

impl fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionToken(hidden)")
    }
}

/// What is stored of a session token: the SHA-256 of its text.
///
/// Thus a copy of the database holds no token that works. A fast hash is
/// sufficient here, but not for passwords. A token has 256 random bits, so
/// nobody can guess it from its hash. A session is found by a lookup of
/// its hash, so no token is ever compared with another.
///
/// ```
/// use sokkel_accounts::TokenHash;
///
/// let hash = TokenHash::of("a token");
/// assert_eq!(hash.as_bytes().len(), 32);
/// assert_eq!(TokenHash::from_bytes(hash.as_bytes()), Some(hash));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct TokenHash([u8; 32]);

impl TokenHash {
    /// The hash of `token`'s text (its UTF-8 bytes).
    ///
    /// ```
    /// use sokkel_accounts::TokenHash;
    ///
    /// assert_eq!(TokenHash::of("x"), TokenHash::of("x"));
    /// assert_ne!(TokenHash::of("x"), TokenHash::of("y"));
    /// ```
    pub fn of(token: &str) -> TokenHash {
        TokenHash(Sha256::digest(token.as_bytes()).into())
    }

    /// The 32 bytes, as stored.
    ///
    /// ```
    /// use sokkel_accounts::TokenHash;
    ///
    /// let stored: Vec<u8> = TokenHash::of("x").as_bytes().to_vec();
    /// assert_eq!(stored.len(), 32);
    /// ```
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// A hash read back from storage. None unless it is 32 bytes.
    ///
    /// ```
    /// use sokkel_accounts::TokenHash;
    ///
    /// assert!(TokenHash::from_bytes(&[0; 31]).is_none());
    /// assert!(TokenHash::from_bytes(&[0; 32]).is_some());
    /// ```
    pub fn from_bytes(bytes: &[u8]) -> Option<TokenHash> {
        bytes.try_into().ok().map(TokenHash)
    }
}

impl fmt::Debug for TokenHash {
    /// The first four bytes, enough to tell hashes apart in a test.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TokenHash({}..)", hex(&self.0[..4]))
    }
}

/// Bytes as lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// How long a session lasts.
///
/// - **Idle**: a session without use for longer than this has ended. Each
///   use renews it, so a session in regular use continues (sliding
///   expiry).
/// - **Maximum age** (optional): a session older than this has ended,
///   however much it is used.
/// - **Renewal interval**: a use within this time of the last recorded use
///   is not recorded, to save a write per request. The idle time then
///   counts from the last recorded use. Thus the session can end up to
///   this much sooner. Zero (the default) records every use.
///
/// The default is 30 days idle, no maximum age, and every use recorded. An
/// app used weekly thus never asks for the password again. A token left
/// behind (a lost phone, a log file) stops after a limited time.
///
/// ```
/// use std::time::Duration;
/// use chrono::{TimeDelta, Utc};
/// use sokkel_accounts::SessionPolicy;
///
/// const DAY: Duration = Duration::from_secs(24 * 3600);
/// let policy = SessionPolicy::new(30 * DAY).with_max_age(365 * DAY);
///
/// let opened = Utc::now();
/// let used = opened + TimeDelta::days(20);
/// assert!(!policy.lapsed(opened, used, used + TimeDelta::days(30)));
/// assert!(policy.lapsed(opened, used, used + TimeDelta::days(31)));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionPolicy {
    idle: Duration,
    max_age: Option<Duration>,
    renew_after: Duration,
}

impl SessionPolicy {
    /// Sessions that end after `idle` without use. There is no maximum
    /// age, and every use is recorded.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::SessionPolicy;
    ///
    /// let policy = SessionPolicy::new(Duration::from_secs(3600));
    /// assert_eq!(policy.idle(), Duration::from_secs(3600));
    /// assert_eq!(policy.max_age(), None);
    /// ```
    pub const fn new(idle: Duration) -> SessionPolicy {
        SessionPolicy {
            idle,
            max_age: None,
            renew_after: Duration::ZERO,
        }
    }

    /// The same, but every session ends `max_age` after it opened.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::SessionPolicy;
    ///
    /// let day = Duration::from_secs(24 * 3600);
    /// let policy = SessionPolicy::new(day).with_max_age(7 * day);
    /// assert_eq!(policy.max_age(), Some(7 * day));
    /// ```
    pub const fn with_max_age(mut self, max_age: Duration) -> SessionPolicy {
        self.max_age = Some(max_age);
        self
    }

    /// The same, but a use is recorded only when the last recorded use is
    /// at least `interval` old.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::SessionPolicy;
    ///
    /// let policy = SessionPolicy::default().with_renew_after(Duration::from_secs(60));
    /// assert_eq!(policy.renew_after(), Duration::from_secs(60));
    /// ```
    pub const fn with_renew_after(mut self, interval: Duration) -> SessionPolicy {
        self.renew_after = interval;
        self
    }

    /// How long a session can stay without use.
    ///
    /// ```
    /// use sokkel_accounts::SessionPolicy;
    ///
    /// assert_eq!(SessionPolicy::default().idle().as_secs(), 30 * 24 * 3600);
    /// ```
    pub const fn idle(&self) -> Duration {
        self.idle
    }

    /// How long a session may last at all, if limited.
    ///
    /// ```
    /// use sokkel_accounts::SessionPolicy;
    ///
    /// assert_eq!(SessionPolicy::default().max_age(), None);
    /// ```
    pub const fn max_age(&self) -> Option<Duration> {
        self.max_age
    }

    /// How old the last recorded use must be before another is recorded.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::SessionPolicy;
    ///
    /// assert_eq!(SessionPolicy::default().renew_after(), Duration::ZERO);
    /// ```
    pub const fn renew_after(&self) -> Duration {
        self.renew_after
    }

    /// Whether a session opened at `opened` and last used at `last_used`
    /// has ended by `now`. It has ended if it had no use for longer than
    /// [`idle`](Self::idle), or if it is older than the [maximum
    /// age](Self::max_age).
    ///
    /// ```
    /// use std::time::Duration;
    /// use chrono::{TimeDelta, Utc};
    /// use sokkel_accounts::SessionPolicy;
    ///
    /// let policy = SessionPolicy::new(Duration::from_secs(3600));
    /// let t = Utc::now();
    /// assert!(!policy.lapsed(t, t, t + TimeDelta::seconds(3600)));
    /// assert!(policy.lapsed(t, t, t + TimeDelta::seconds(3601)));
    /// ```
    pub fn lapsed(
        &self,
        opened: DateTime<Utc>,
        last_used: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> bool {
        now - last_used > delta(self.idle) || self.max_age.is_some_and(|m| now - opened > delta(m))
    }

    /// Whether to record a use at `now`. The last recorded use was at
    /// `last_used`.
    ///
    /// ```
    /// use std::time::Duration;
    /// use chrono::{TimeDelta, Utc};
    /// use sokkel_accounts::SessionPolicy;
    ///
    /// let t = Utc::now();
    /// assert!(SessionPolicy::default().needs_renewal(t, t));
    /// let lazy = SessionPolicy::default().with_renew_after(Duration::from_secs(60));
    /// assert!(!lazy.needs_renewal(t, t + TimeDelta::seconds(59)));
    /// assert!(lazy.needs_renewal(t, t + TimeDelta::seconds(60)));
    /// ```
    pub fn needs_renewal(&self, last_used: DateTime<Utc>, now: DateTime<Utc>) -> bool {
        now - last_used >= delta(self.renew_after)
    }
}

impl Default for SessionPolicy {
    fn default() -> SessionPolicy {
        SessionPolicy::new(Duration::from_secs(30 * 24 * 3600))
    }
}

/// A `Duration` as chrono's, saturating at chrono's maximum.
fn delta(d: Duration) -> TimeDelta {
    TimeDelta::from_std(d).unwrap_or(TimeDelta::MAX)
}

/// The most characters of a session's label that are kept.
///
/// ```
/// use sokkel_accounts::session::{LABEL_CHARS, label};
///
/// assert_eq!(label(&"x".repeat(500)).chars().count(), LABEL_CHARS);
/// ```
pub const LABEL_CHARS: usize = 120;

/// A session's label as kept. The device sends it to name itself (such as
/// "Firefox on a Mac"). Its control characters are removed, and it is
/// trimmed and cut to [`LABEL_CHARS`] characters. In a list of sessions,
/// it says which is which.
///
/// ```
/// use sokkel_accounts::session::label;
///
/// assert_eq!(label("  Firefox on a Mac "), "Firefox on a Mac");
/// assert_eq!(label("Fire\0fox\n"), "Firefox");
/// ```
#[must_use]
pub fn label(sent: &str) -> String {
    let shown: String = sent.chars().filter(|c| !c.is_control()).collect();
    shown.trim().chars().take(LABEL_CHARS).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn tokens_are_long_and_only_their_hash_is_kept() {
        let token = SessionToken::generate();
        assert_eq!(token.as_str().len(), 64);
        assert!(
            token
                .as_str()
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
        );
        assert_eq!(
            token.hash().as_bytes().as_slice(),
            Sha256::digest(token.as_str().as_bytes()).as_slice()
        );
        assert_ne!(SessionToken::generate(), token);
    }

    #[test]
    fn a_known_token_has_a_known_hash() {
        // SHA-256 of "abc", so stored hashes stay readable across versions.
        assert_eq!(
            hex(TokenHash::of("abc").as_bytes()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_session_lapses_after_thirty_days_unused() {
        let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let policy = SessionPolicy::default();
        assert!(!policy.lapsed(start, start, start + TimeDelta::days(30)));
        assert!(policy.lapsed(
            start,
            start,
            start + TimeDelta::days(30) + TimeDelta::seconds(1)
        ));
    }

    #[test]
    fn a_maximum_age_ends_a_session_in_use() {
        let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let day = Duration::from_secs(24 * 3600);
        let policy = SessionPolicy::new(day).with_max_age(3 * day);
        let now = start + TimeDelta::days(3) + TimeDelta::seconds(1);
        assert!(policy.lapsed(start, now, now));
        assert!(!SessionPolicy::new(day).lapsed(start, now, now));
    }

    #[test]
    fn labels_are_trimmed_and_cut() {
        assert_eq!(label(" a "), "a");
        assert_eq!(label("\0"), "");
        assert_eq!(label("\0 a\0b\r\n\u{1b}c \0"), "abc");
        assert_eq!(label(&"ø".repeat(200)), "ø".repeat(LABEL_CHARS));
    }
}
