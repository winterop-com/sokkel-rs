//! Sign-in lockout: too many failures for one key within a window lock
//! that key until the window has passed.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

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
    /// `max_failures` failures within `window` lock a key. At least one
    /// failure is needed; zero counts as one.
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
/// A key is locked while it has [`max_failures`](LockoutPolicy::max_failures)
/// failures within the last [`window`](LockoutPolicy::window), and unlocks
/// when the oldest of them is a window old; a success
/// [clears](Lockout::clear) it. The caller picks the key: for signing in,
/// the [normalized](crate::Email::normalize) email, so guessing one
/// account's password from many addresses is stopped as well as from one.
///
/// Check before trying, and do not count a failure while locked: the
/// lock then lifts on time however many guesses keep arriving.
///
/// Shared between threads (`&self` everywhere); put it in an `Arc`, or in
/// the state the server shares. Memory is bounded per key (the last
/// `max_failures` times), and keys whose failures have all expired are
/// swept as new ones arrive.
///
/// Counts live in one process: with several instances of a server, each
/// counts its own, so a guesser spread across them gets that many more
/// tries. Counts do not survive a restart.
///
/// ```
/// use sokkel_accounts::Lockout;
///
/// let lockout = Lockout::default(); // 5 failures in 15 minutes
/// for _ in 0..5 {
///     assert!(!lockout.is_locked("ada@example.org"));
///     lockout.record_failure("ada@example.org");
/// }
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
    failures: HashMap<String, VecDeque<Instant>>,
    /// The number of keys at which expired ones are swept next.
    sweep_at: usize,
}

/// The fewest keys kept before sweeping starts.
const SWEEP_FLOOR: usize = 1024;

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
        let state = self.state();
        let failures = state.failures.get(key)?;
        if failures.len() < self.policy.max_failures {
            return None;
        }
        let oldest = *failures.front()?;
        let unlocks = oldest + self.policy.window;
        (unlocks > now).then(|| unlocks - now)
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
        let policy = self.policy;
        let mut state = self.state();
        let failures = state.failures.entry(key.to_owned()).or_default();
        failures.push_back(now);
        while failures.len() > policy.max_failures {
            failures.pop_front();
        }
        if state.failures.len() >= state.sweep_at {
            state
                .failures
                .retain(|_, times| times.back().is_some_and(|t| now < *t + policy.window));
            state.sweep_at = (state.failures.len() * 2).max(SWEEP_FLOOR);
        }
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
        self.state().failures.remove(key);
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
        assert!(state.failures.contains_key("new"));
    }
}
