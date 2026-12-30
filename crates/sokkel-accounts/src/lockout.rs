//! Sign-in lockout: too many failures for one key within a window lock
//! that key until the window has passed.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::Email;

/// How many failures lock a key, and for how long they count.
///
/// The default is 5 failures within 15 minutes.
///
/// ```
/// use std::time::Duration;
/// use sokkel_accounts::LockoutPolicy;
///
/// let policy = LockoutPolicy::new(5, Duration::from_secs(15 * 60));
/// assert_eq!(policy, LockoutPolicy::default());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockoutPolicy {
    max_failures: usize,
    window: Duration,
}

impl LockoutPolicy {
    /// `max_failures` failures within `window` lock a key. The minimum is
    /// one failure: zero counts as one.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::LockoutPolicy;
    ///
    /// let policy = LockoutPolicy::new(3, Duration::from_secs(60));
    /// assert_eq!((policy.max_failures(), policy.window().as_secs()), (3, 60));
    /// ```
    pub const fn new(max_failures: usize, window: Duration) -> LockoutPolicy {
        LockoutPolicy {
            max_failures: if max_failures == 0 { 1 } else { max_failures },
            window,
        }
    }

    /// How many failures within the window lock a key.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::LockoutPolicy::default().max_failures(), 5);
    /// ```
    pub const fn max_failures(&self) -> usize {
        self.max_failures
    }

    /// How long a failure counts.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::LockoutPolicy::default().window().as_secs(), 15 * 60);
    /// ```
    pub const fn window(&self) -> Duration {
        self.window
    }
}

impl Default for LockoutPolicy {
    fn default() -> LockoutPolicy {
        LockoutPolicy::new(5, Duration::from_secs(15 * 60))
    }
}

/// Failures counted per key, in memory, under a [`LockoutPolicy`].
///
/// A key is locked while it has
/// [`max_failures`](LockoutPolicy::max_failures) failures within the last
/// [`window`](LockoutPolicy::window). It unlocks when the oldest of them
/// is a window old. A success [clears](Lockout::clear) it.
///
/// The caller picks the key. For a sign-in, use the
/// [normalized](crate::Email::normalize) email. This stops guesses at the
/// password of one account from many addresses, and also from one.
///
/// Call [`attempt`](Lockout::attempt) before the work that checks a
/// try, such as the hash of a password. It checks the key and counts the
/// try in one step, so tries that arrive at the same time cannot pass the
/// limit. Then tell the [`Attempt`] how the try ended.
///
/// [`is_locked`](Lockout::is_locked) and
/// [`record_failure`](Lockout::record_failure) are two steps. Use them
/// only where one caller at a time tries a key.
///
/// Threads can share it (`&self` everywhere). Put it in an `Arc`, or in
/// the state that the server shares.
///
/// Each key takes a bounded amount of memory. The lockout keeps the last
/// `max_failures` times of a key. It keeps the SHA-256 of a key that is
/// longer than an email address can be. When a count arrives, the lockout
/// drops the keys whose failures have all expired. It does that one time
/// in each window, and also when the number of keys doubles.
///
/// Counts are in one process. With several instances of a server, each
/// counts its own. Thus a person who guesses across them gets that many
/// more tries. Counts do not survive a restart.
///
/// ```
/// use sokkel_accounts::Lockout;
///
/// let lockout = Lockout::default(); // 5 failures in 15 minutes
/// let mut tries = 0;
/// while let Ok(attempt) = lockout.attempt("ada@example.org") {
///     attempt.failed(); // a wrong password
///     tries += 1;
/// }
/// assert_eq!(tries, 5);
/// assert!(lockout.is_locked("ada@example.org"));
/// assert!(!lockout.is_locked("grace@example.org"));
/// assert!(lockout.retry_after("ada@example.org").is_some());
///
/// lockout.clear("ada@example.org");
/// assert!(!lockout.is_locked("ada@example.org"));
/// ```
#[derive(Debug)]
pub struct Lockout {
    policy: LockoutPolicy,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// Each key's latest failures, oldest first, at most `max_failures`.
    failures: HashMap<Kept, VecDeque<Instant>>,
    /// The number of keys at which expired ones are swept next.
    sweep_at: usize,
    /// When expired keys were last swept.
    swept: Option<Instant>,
}

/// The fewest keys at which their number starts a sweep.
const SWEEP_FLOOR: usize = 1024;

/// A key as the lockout keeps it: the text, or the SHA-256 of a text that
/// is longer than an email address can be. Thus no key is large.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Kept {
    Text(String),
    Digest([u8; 32]),
}

impl Kept {
    fn of(key: &str) -> Kept {
        if key.len() <= Email::MAX_LEN {
            Kept::Text(key.to_owned())
        } else {
            Kept::Digest(Sha256::digest(key.as_bytes()).into())
        }
    }
}

impl State {
    /// How long from `now` until `key` unlocks, or none when it is not
    /// locked at `now`.
    fn retry_after(&self, policy: LockoutPolicy, key: &Kept, now: Instant) -> Option<Duration> {
        let failures = self.failures.get(key)?;
        if failures.len() < policy.max_failures {
            return None;
        }
        let oldest = *failures.front()?;
        // A window too long for the clock has no end.
        let Some(unlocks) = oldest.checked_add(policy.window) else {
            return Some(policy.window);
        };
        (unlocks > now).then(|| unlocks - now)
    }

    /// Count one failure for `key` at `now`, and sweep expired keys when
    /// a sweep is due.
    fn count(&mut self, policy: LockoutPolicy, key: Kept, now: Instant) {
        let failures = self.failures.entry(key).or_default();
        failures.push_back(now);
        while failures.len() > policy.max_failures {
            failures.pop_front();
        }
        let a_window_passed = self
            .swept
            .is_none_or(|swept| now.saturating_duration_since(swept) >= policy.window);
        if a_window_passed || self.failures.len() >= self.sweep_at {
            self.failures.retain(|_, times| {
                times.back().is_some_and(|t| {
                    t.checked_add(policy.window)
                        .is_none_or(|expires| now < expires)
                })
            });
            self.sweep_at = (self.failures.len() * 2).max(SWEEP_FLOOR);
            self.swept = Some(now);
        }
    }
}

/// One try that a [`Lockout`] counted, from [`Lockout::attempt`].
///
/// Tell it how the try ended:
///
/// - [`failed`](Attempt::failed) keeps the count.
/// - [`succeeded`](Attempt::succeeded) clears the key.
/// - A drop without an answer takes the count back. Thus a try that an
///   error stopped, such as a database error, is not a failure.
///
/// ```
/// use std::time::Duration;
/// use sokkel_accounts::{Lockout, LockoutPolicy};
///
/// let lockout = Lockout::new(LockoutPolicy::new(1, Duration::from_secs(60)));
///
/// // An error stops the try before it has an answer: no count.
/// let attempt = lockout.attempt("ada@example.org");
/// assert!(attempt.is_ok());
/// drop(attempt);
/// assert!(!lockout.is_locked("ada@example.org"));
///
/// // A wrong password: the count stays.
/// if let Ok(attempt) = lockout.attempt("ada@example.org") {
///     attempt.failed();
/// }
/// assert!(lockout.is_locked("ada@example.org"));
/// ```
#[derive(Debug)]
#[must_use = "a dropped attempt takes its count back: call `failed` or `succeeded`"]
pub struct Attempt<'a> {
    lockout: &'a Lockout,
    key: Kept,
    at: Instant,
    /// Whether the try has its answer, so a drop leaves the count.
    answered: bool,
}

impl Attempt<'_> {
    /// The try failed: its count stays until it is a window old.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::{Lockout, LockoutPolicy};
    ///
    /// let lockout = Lockout::new(LockoutPolicy::new(1, Duration::from_secs(60)));
    /// if let Ok(attempt) = lockout.attempt("k") {
    ///     attempt.failed();
    /// }
    /// assert!(lockout.attempt("k").is_err());
    /// ```
    pub fn failed(mut self) {
        self.answered = true;
    }

    /// The try succeeded: the lockout forgets every count of the key, as
    /// [`Lockout::clear`] does.
    ///
    /// ```
    /// use sokkel_accounts::Lockout;
    ///
    /// let lockout = Lockout::default();
    /// lockout.record_failure("k");
    /// if let Ok(attempt) = lockout.attempt("k") {
    ///     attempt.succeeded();
    /// }
    /// assert_eq!(lockout.retry_after("k"), None);
    /// ```
    pub fn succeeded(mut self) {
        self.answered = true;
        self.lockout.state().failures.remove(&self.key);
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        let mut state = self.lockout.state();
        let Some(times) = state.failures.get_mut(&self.key) else {
            return;
        };
        if let Some(index) = times.iter().rposition(|t| *t == self.at) {
            times.remove(index);
        }
        if times.is_empty() {
            state.failures.remove(&self.key);
        }
    }
}

impl Lockout {
    /// A lockout with no failures yet, under `policy`.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::{Lockout, LockoutPolicy};
    ///
    /// let lockout = Lockout::new(LockoutPolicy::new(3, Duration::from_secs(60)));
    /// assert_eq!(lockout.policy().max_failures(), 3);
    /// ```
    pub fn new(policy: LockoutPolicy) -> Lockout {
        Lockout {
            policy,
            state: Mutex::new(State {
                failures: HashMap::new(),
                sweep_at: SWEEP_FLOOR,
                swept: None,
            }),
        }
    }

    /// The policy it counts under.
    ///
    /// ```
    /// use sokkel_accounts::{Lockout, LockoutPolicy};
    ///
    /// assert_eq!(Lockout::default().policy(), LockoutPolicy::default());
    /// ```
    pub fn policy(&self) -> LockoutPolicy {
        self.policy
    }

    /// Whether `key` is locked now.
    ///
    /// ```
    /// use sokkel_accounts::Lockout;
    ///
    /// assert!(!Lockout::default().is_locked("anyone"));
    /// ```
    pub fn is_locked(&self, key: &str) -> bool {
        self.is_locked_at(key, Instant::now())
    }

    /// Whether `key` is locked at `now`.
    ///
    /// ```
    /// use std::time::{Duration, Instant};
    /// use sokkel_accounts::{Lockout, LockoutPolicy};
    ///
    /// let lockout = Lockout::new(LockoutPolicy::new(1, Duration::from_secs(60)));
    /// let t = Instant::now();
    /// lockout.record_failure_at("k", t);
    /// assert!(lockout.is_locked_at("k", t + Duration::from_secs(59)));
    /// assert!(!lockout.is_locked_at("k", t + Duration::from_secs(60)));
    /// ```
    pub fn is_locked_at(&self, key: &str, now: Instant) -> bool {
        self.retry_after_at(key, now).is_some()
    }

    /// How long until `key` unlocks, or none when it is not locked. For a
    /// `Retry-After` header.
    ///
    /// ```
    /// use sokkel_accounts::Lockout;
    ///
    /// assert_eq!(Lockout::default().retry_after("anyone"), None);
    /// ```
    pub fn retry_after(&self, key: &str) -> Option<Duration> {
        self.retry_after_at(key, Instant::now())
    }

    /// How long from `now` until `key` unlocks, or none when it is not
    /// locked at `now`.
    ///
    /// ```
    /// use std::time::{Duration, Instant};
    /// use sokkel_accounts::{Lockout, LockoutPolicy};
    ///
    /// let lockout = Lockout::new(LockoutPolicy::new(2, Duration::from_secs(60)));
    /// let t = Instant::now();
    /// lockout.record_failure_at("k", t);
    /// lockout.record_failure_at("k", t + Duration::from_secs(10));
    /// // Locked until the first failure is a window old.
    /// assert_eq!(lockout.retry_after_at("k", t + Duration::from_secs(20)), Some(Duration::from_secs(40)));
    /// ```
    pub fn retry_after_at(&self, key: &str, now: Instant) -> Option<Duration> {
        self.state().retry_after(self.policy, &Kept::of(key), now)
    }

    /// Count one try for `key` now, unless the key is locked. The check
    /// and the count are one step. Of the tries that arrive at the same
    /// time, only as many as the policy allows get an [`Attempt`]. The
    /// others get the time until the key unlocks.
    ///
    /// Call it before the work that checks the try. A try counts as a
    /// failure until its [`Attempt`] says how it ended.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::{Lockout, LockoutPolicy};
    ///
    /// let lockout = Lockout::new(LockoutPolicy::new(2, Duration::from_secs(60)));
    /// // Three tries start before one of them has an answer.
    /// let first = lockout.attempt("ada@example.org");
    /// let second = lockout.attempt("ada@example.org");
    /// let third = lockout.attempt("ada@example.org");
    /// assert!(first.is_ok() && second.is_ok());
    /// assert!(third.is_err_and(|retry_after| retry_after <= Duration::from_secs(60)));
    /// ```
    pub fn attempt(&self, key: &str) -> Result<Attempt<'_>, Duration> {
        self.attempt_at(key, Instant::now())
    }

    /// Count one try for `key` at `now`, unless the key is locked at
    /// `now`.
    ///
    /// ```
    /// use std::time::{Duration, Instant};
    /// use sokkel_accounts::{Lockout, LockoutPolicy};
    ///
    /// let lockout = Lockout::new(LockoutPolicy::new(1, Duration::from_secs(60)));
    /// let t = Instant::now();
    /// if let Ok(attempt) = lockout.attempt_at("k", t) {
    ///     attempt.failed();
    /// }
    /// let locked = lockout.attempt_at("k", t + Duration::from_secs(20));
    /// assert_eq!(locked.err(), Some(Duration::from_secs(40)));
    /// assert!(lockout.attempt_at("k", t + Duration::from_secs(60)).is_ok());
    /// ```
    pub fn attempt_at(&self, key: &str, now: Instant) -> Result<Attempt<'_>, Duration> {
        let key = Kept::of(key);
        let mut state = self.state();
        if let Some(retry_after) = state.retry_after(self.policy, &key, now) {
            return Err(retry_after);
        }
        state.count(self.policy, key.clone(), now);
        Ok(Attempt {
            lockout: self,
            key,
            at: now,
            answered: false,
        })
    }

    /// Count one failure for `key` now.
    ///
    /// ```
    /// use sokkel_accounts::Lockout;
    ///
    /// let lockout = Lockout::default();
    /// lockout.record_failure("ada@example.org");
    /// assert!(!lockout.is_locked("ada@example.org"));
    /// ```
    pub fn record_failure(&self, key: &str) {
        self.record_failure_at(key, Instant::now());
    }

    /// Count one failure for `key` at `now`.
    ///
    /// ```
    /// use std::time::{Duration, Instant};
    /// use sokkel_accounts::{Lockout, LockoutPolicy};
    ///
    /// let lockout = Lockout::new(LockoutPolicy::new(2, Duration::from_secs(60)));
    /// let t = Instant::now();
    /// lockout.record_failure_at("k", t);
    /// // A failure a window later is the first of a new count.
    /// lockout.record_failure_at("k", t + Duration::from_secs(60));
    /// assert!(!lockout.is_locked_at("k", t + Duration::from_secs(60)));
    /// ```
    pub fn record_failure_at(&self, key: &str, now: Instant) {
        self.state().count(self.policy, Kept::of(key), now);
    }

    /// Forget `key`'s failures, after a success.
    ///
    /// ```
    /// use sokkel_accounts::Lockout;
    ///
    /// let lockout = Lockout::default();
    /// lockout.record_failure("k");
    /// lockout.clear("k");
    /// ```
    pub fn clear(&self, key: &str) {
        self.state().failures.remove(&Kept::of(key));
    }

    /// The state; a panic while it was held does not lose it.
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for Lockout {
    fn default() -> Lockout {
        Lockout::new(LockoutPolicy::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn five_failures_lock_a_key_until_cleared() {
        let lockout = Lockout::default();
        for _ in 0..5 {
            assert!(!lockout.is_locked("a"));
            lockout.record_failure("a");
        }
        assert!(lockout.is_locked("a"));
        assert!(!lockout.is_locked("b"));
        lockout.clear("a");
        assert!(!lockout.is_locked("a"));
    }

    #[test]
    fn the_lock_lifts_when_the_oldest_failure_is_a_window_old() {
        let lockout = Lockout::default();
        let t = Instant::now();
        for i in 0..5 {
            lockout.record_failure_at("a", t + i * MINUTE);
        }
        assert!(lockout.is_locked_at("a", t + 4 * MINUTE));
        assert_eq!(
            lockout.retry_after_at("a", t + 4 * MINUTE),
            Some(11 * MINUTE)
        );
        assert!(lockout.is_locked_at("a", t + 15 * MINUTE - Duration::from_millis(1)));
        assert!(!lockout.is_locked_at("a", t + 15 * MINUTE));
        // One more failure then locks again, on the four still counting.
        lockout.record_failure_at("a", t + 15 * MINUTE);
        assert!(lockout.is_locked_at("a", t + 15 * MINUTE));
        assert!(!lockout.is_locked_at("a", t + 16 * MINUTE));
    }

    #[test]
    fn failures_spread_out_never_lock() {
        let lockout = Lockout::default();
        let t = Instant::now();
        for i in 0..20 {
            let at = t + i * 4 * MINUTE;
            assert!(!lockout.is_locked_at("a", at));
            lockout.record_failure_at("a", at);
        }
    }

    #[test]
    fn expired_keys_are_swept() {
        let lockout = Lockout::default();
        let t = Instant::now();
        for i in 0..SWEEP_FLOOR - 1 {
            lockout.record_failure_at(&format!("old{i}"), t);
        }
        lockout.record_failure_at("new", t + 16 * MINUTE);
        let state = lockout.state();
        assert_eq!(state.failures.len(), 1);
        assert!(state.failures.contains_key(&Kept::of("new")));
    }

    #[test]
    fn expired_keys_are_swept_when_there_are_few() {
        let lockout = Lockout::default();
        let t = Instant::now();
        for i in 0..10 {
            lockout.record_failure_at(&format!("old{i}"), t);
        }
        lockout.record_failure_at("new", t + 16 * MINUTE);
        assert_eq!(lockout.state().failures.len(), 1);
    }

    #[test]
    fn a_long_key_is_not_kept_as_text() {
        let lockout = Lockout::default();
        let long = "a".repeat(100_000);
        for _ in 0..5 {
            lockout.record_failure(&long);
        }
        assert!(lockout.is_locked(&long));
        // Another long key has its own count.
        assert!(!lockout.is_locked(&"a".repeat(100_001)));
        // The debug text shows all that the lockout keeps.
        assert!(format!("{lockout:?}").len() < 10_000);
    }

    #[test]
    fn tries_at_the_same_time_do_not_pass_the_limit() {
        let lockout = Lockout::default();
        let tries: Vec<_> = (0..20).map(|_| lockout.attempt("a")).collect();
        assert_eq!(tries.iter().filter(|t| t.is_ok()).count(), 5);
        assert_eq!(tries.iter().filter(|t| t.is_err()).count(), 15);
    }

    #[test]
    fn a_try_without_an_answer_is_not_a_failure() {
        let lockout = Lockout::default();
        for _ in 0..20 {
            assert!(lockout.attempt("a").is_ok());
        }
        assert!(lockout.state().failures.is_empty());
    }

    #[test]
    fn a_success_clears_the_failures_of_a_key() {
        let lockout = Lockout::default();
        for _ in 0..4 {
            lockout.attempt("a").unwrap().failed();
        }
        lockout.attempt("a").unwrap().succeeded();
        assert!(lockout.state().failures.is_empty());
    }

    #[test]
    fn a_window_without_an_end_locks_until_cleared() {
        let lockout = Lockout::new(LockoutPolicy::new(1, Duration::MAX));
        lockout.attempt("a").unwrap().failed();
        assert_eq!(lockout.retry_after("a"), Some(Duration::MAX));
        assert!(lockout.attempt("a").is_err());
        lockout.clear("a");
        assert!(lockout.attempt("a").is_ok());
    }
}
