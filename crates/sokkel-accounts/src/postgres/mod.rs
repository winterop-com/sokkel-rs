//! Accounts, sessions and the first-run claim in Postgres (the `postgres`
//! feature).
//!
//! [`Accounts`] has the pool and the policies, and runs each flow:
//!
//! - sign up, sign in, sign out, and sign out everywhere
//! - authenticate a token
//! - grant and revoke roles
//! - claim a fresh installation
//!
//! Its tables come from [`MIGRATOR`]. See the [crate
//! guide](crate#storage-in-postgres).

mod migrate;

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use sqlx::{Connection, PgConnection, PgExecutor, PgPool};
use thiserror::Error;
use uuid::Uuid;

pub use crate::AccountId;
pub use migrate::{MIGRATIONS_TABLE, MIGRATOR};

use tokio::sync::Semaphore;

use crate::{
    Email, HashError, HashingPolicy, Lockout, LockoutPolicy, PasswordError, PasswordRules, Role,
    RoleSet, SessionPolicy, SessionToken, SetupCode, TokenHash, session,
};

/// An account as stored: its id, email, roles and when it was made. The
/// hash of its password stays in the database.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_accounts::doc_support::with_database(|pool| async move {
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum R { Member }
/// # impl sokkel_accounts::Role for R {
/// #     const ALL: &'static [R] = &[R::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// use sokkel_accounts::RoleSet;
/// use sokkel_accounts::postgres::Accounts;
///
/// let accounts = Accounts::<R>::new(pool);
/// let new = accounts.sign_up("Ada@example.org", "correct horse", RoleSet::new([R::Member]), "").await?;
/// let account = new.account;
/// assert_eq!(account.email().as_str(), "Ada@example.org");
/// assert!(account.roles().contains(R::Member));
/// assert!(account.created_at() <= chrono::Utc::now());
/// assert_eq!(accounts.account(account.id()).await?.map(|a| a.id()), Some(account.id()));
/// # Ok(()) }).await }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account<R: Role> {
    id: AccountId,
    email: Email,
    roles: RoleSet<R>,
    created_at: DateTime<Utc>,
}

impl<R: Role> Account<R> {
    /// Its id.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(account: sokkel_accounts::postgres::Account<R>) {
    /// let id: sokkel_accounts::postgres::AccountId = account.id();
    /// # }
    /// ```
    pub fn id(&self) -> AccountId {
        self.id
    }

    /// Its email address, as typed.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(account: sokkel_accounts::postgres::Account<R>) {
    /// println!("{}", account.email().as_str());
    /// # }
    /// ```
    pub fn email(&self) -> &Email {
        &self.email
    }

    /// The roles it holds.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(account: sokkel_accounts::postgres::Account<R>) {
    /// let is_member = account.roles().contains(R::Member);
    /// # }
    /// ```
    pub fn roles(&self) -> &RoleSet<R> {
        &self.roles
    }

    /// When it was made.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(account: sokkel_accounts::postgres::Account<R>) {
    /// assert!(account.created_at() <= chrono::Utc::now());
    /// # }
    /// ```
    pub fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }
}

/// The caller: the account that a session token belongs to, with its roles
/// as they are now. [`Accounts::authenticate`] gives it, and the `axum`
/// extractor gives it to handlers.
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum R { Member, Admin }
/// # impl sokkel_accounts::Role for R {
/// #     const ALL: &'static [R] = &[R::Member, R::Admin];
/// #     fn name(self) -> &'static str { match self { R::Member => "member", R::Admin => "admin" } }
/// #     fn implies(self, other: R) -> bool { self == other || self == R::Admin }
/// # }
/// use sokkel_accounts::RoleSet;
/// use sokkel_accounts::postgres::{AccountId, Caller};
///
/// let caller = Caller { account: AccountId::new(uuid::Uuid::nil()), roles: RoleSet::new([R::Admin]) };
/// assert!(caller.may(R::Member));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller<R: Role> {
    /// The signed-in account.
    pub account: AccountId,
    /// What it may do.
    pub roles: RoleSet<R>,
}

impl<R: Role> Caller<R> {
    /// Whether the caller's roles allow what `role` may do.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::{AccountId, Caller};
    ///
    /// let caller = Caller { account: AccountId::new(uuid::Uuid::nil()), roles: RoleSet::<R>::empty() };
    /// assert!(!caller.may(R::Member));
    /// ```
    pub fn may(&self, role: R) -> bool {
        self.roles.allows(role)
    }
}

/// A session that just opened: its token, to send to the client this once,
/// and the signed-in account.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_accounts::doc_support::with_database(|pool| async move {
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum R { Member }
/// # impl sokkel_accounts::Role for R {
/// #     const ALL: &'static [R] = &[R::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// use sokkel_accounts::RoleSet;
/// use sokkel_accounts::postgres::Accounts;
///
/// let accounts = Accounts::<R>::new(pool);
/// let new = accounts.sign_up("ada@example.org", "correct horse", RoleSet::empty(), "").await?;
/// let body = serde_json::json!({ "token": new.token.as_str(), "email": new.account.email() });
/// # Ok(()) }).await }
/// ```
#[derive(Debug)]
pub struct NewSession<R: Role> {
    /// The session's token. It is shown once: only its hash is kept.
    pub token: SessionToken,
    /// The account it is for.
    pub account: Account<R>,
}

/// Why a flow refused or failed.
///
/// The refusals have stable meanings that an application can map to its
/// own codes. With the `axum` feature, each is also a
/// [`Problem`](sokkel_problems::Problem) with a status and a stable code
/// (in brackets below). The last three are failures of the server, not of
/// the caller.
///
/// ```
/// use sokkel_accounts::postgres::Error;
///
/// let refusal = Error::BadCredentials;
/// assert_eq!(refusal.to_string(), "The email or the password is wrong.");
/// assert!(!refusal.is_failure());
/// ```
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    /// Not an email address (400 `bad_email`).
    #[error("That is not an email address.")]
    BadEmail,
    /// A new password does not obey the rules (400 `weak_password`).
    #[error(transparent)]
    WeakPassword(PasswordError),
    /// An account has this email already (409 `email_taken`).
    #[error("That email already has an account.")]
    EmailTaken,
    /// The email has no account, or the password is wrong (401
    /// `bad_credentials`). The answer never says which of the two. Thus
    /// nobody can use it to find accounts.
    #[error("The email or the password is wrong.")]
    BadCredentials,
    /// Too many wrong passwords for this email lately (429 `locked_out`).
    #[error("Too many wrong passwords. Try again later.")]
    LockedOut {
        /// How long until the email unlocks.
        retry_after: Duration,
    },
    /// Not the setup code (403 `bad_setup_code`).
    #[error("That is not the setup code.")]
    BadSetupCode,
    /// Too many wrong setup codes lately (429 `too_many_tries`).
    #[error("Too many wrong setup codes. Try again later.")]
    TooManyTries {
        /// How long until the claim unlocks.
        retry_after: Duration,
    },
    /// The installation is claimed already (409 `claimed`).
    #[error("This installation has been claimed already.")]
    Claimed,
    /// No account has this id (404 `not_found`).
    #[error("No such account.")]
    NoSuchAccount,
    /// Stored data cannot be read: an unknown role name, or an email that
    /// is not one. Something other than this crate wrote it.
    #[error("stored account data does not read: {0}")]
    Corrupt(String),
    /// The hash of a password failed.
    #[error(transparent)]
    Hashing(#[from] HashError),
    /// The database failed.
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

impl Error {
    /// Whether this is a failure of the server, and not a refusal of a
    /// request: [`Corrupt`](Error::Corrupt), [`Hashing`](Error::Hashing)
    /// or [`Database`](Error::Database).
    ///
    /// ```
    /// use sokkel_accounts::postgres::Error;
    ///
    /// assert!(Error::Database(sqlx::Error::PoolTimedOut).is_failure());
    /// assert!(!Error::EmailTaken.is_failure());
    /// ```
    pub fn is_failure(&self) -> bool {
        matches!(
            self,
            Error::Corrupt(_) | Error::Hashing(_) | Error::Database(_)
        )
    }
}

/// The result of a flow.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Accounts in Postgres, with their rules: the password rules, how
/// passwords are hashed, how long sessions last, and the lockouts of
/// sign-in and claim.
///
/// A clone is cheap. Clones share the pool, the counts of the lockouts and
/// the limit on hashes at the same time. Make one at start-up and pass it
/// on, or put it in the server's state. It is generic over the
/// application's [`Role`] type.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_accounts::doc_support::with_database(|pool| async move {
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum R { Member }
/// # impl sokkel_accounts::Role for R {
/// #     const ALL: &'static [R] = &[R::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// use std::time::Duration;
/// use sokkel_accounts::{HashingPolicy, LockoutPolicy, PasswordRules, SessionPolicy};
/// use sokkel_accounts::postgres::{Accounts, MIGRATOR};
///
/// MIGRATOR.run(&pool).await?;
/// let day = Duration::from_secs(24 * 3600);
/// let accounts = Accounts::<R>::new(pool)
///     .with_password_rules(PasswordRules::new(12, 1024))
///     .with_hashing_policy(HashingPolicy::new(64 * 1024, 3, 1).with_max_concurrent(2))
///     .with_session_policy(SessionPolicy::new(14 * day).with_max_age(90 * day))
///     .with_lockout_policy(LockoutPolicy::new(5, Duration::from_secs(15 * 60)));
/// assert_eq!(accounts.password_rules().min_chars(), 12);
/// # Ok(()) }).await }
/// ```
pub struct Accounts<R: Role> {
    pool: PgPool,
    rules: PasswordRules,
    hashing: Hashing,
    sessions: SessionPolicy,
    sign_in: Arc<Lockout>,
    claim: Arc<Lockout>,
    roles: PhantomData<fn() -> R>,
}

impl<R: Role> Clone for Accounts<R> {
    fn clone(&self) -> Accounts<R> {
        Accounts {
            pool: self.pool.clone(),
            rules: self.rules,
            hashing: self.hashing.clone(),
            sessions: self.sessions,
            sign_in: Arc::clone(&self.sign_in),
            claim: Arc::clone(&self.claim),
            roles: PhantomData,
        }
    }
}

impl<R: Role> fmt::Debug for Accounts<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Accounts")
            .field("rules", &self.rules)
            .field("hashing", &self.hashing.policy)
            .field("sessions", &self.sessions)
            .field("lockout", &self.sign_in.policy())
            .finish_non_exhaustive()
    }
}

/// An account row as read: id, email, roles, created_at.
type AccountRow = (Uuid, String, Vec<String>, DateTime<Utc>);

/// An account row with its password's hash.
type AccountWithHash = (Uuid, String, Vec<String>, DateTime<Utc>, String);

/// A session row as read: the account's id and roles, when the session
/// opened, when it was last used.
type SessionRow = (Uuid, Vec<String>, DateTime<Utc>, DateTime<Utc>);

/// An account from its row.
fn account<R: Role>((id, email, roles, created_at): AccountRow) -> Result<Account<R>> {
    Ok(Account {
        id: AccountId(id),
        email: Email::parse_stored(&email)
            .map_err(|_| Error::Corrupt(format!("account {id}: the email does not read")))?,
        roles: roles_of(id, &roles)?,
        created_at,
    })
}

/// Roles from their stored names.
fn roles_of<R: Role>(id: Uuid, names: &[String]) -> Result<RoleSet<R>> {
    RoleSet::from_names(names).map_err(|e| Error::Corrupt(format!("account {id}: {e}")))
}

/// Hashing under a policy, at most so many at once, each off the async
/// threads: a hash is slow and fills the policy's memory on purpose.
#[derive(Clone)]
struct Hashing {
    policy: HashingPolicy,
    permits: Arc<Semaphore>,
}

impl Hashing {
    fn new(policy: HashingPolicy) -> Hashing {
        Hashing {
            policy,
            permits: Arc::new(Semaphore::new(policy.max_concurrent())),
        }
    }

    /// The work `f` (hashing or verifying) on a thread for blocking work,
    /// once fewer than the policy's most are running. The turn is held
    /// until `f` returns, even if the caller stops waiting.
    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&HashingPolicy) -> T + Send + 'static,
    ) -> Result<T> {
        let turn = Arc::clone(&self.permits)
            .acquire_owned()
            .await
            .map_err(|_| Error::Hashing(HashError))?;
        let policy = self.policy;
        tokio::task::spawn_blocking(move || {
            let done = f(&policy);
            drop(turn);
            done
        })
        .await
        .map_err(|_| Error::Hashing(HashError))
    }
}

impl<R: Role> Accounts<R> {
    /// Accounts on `pool`, with the default rules:
    ///
    /// - Passwords have 10 characters or more.
    /// - argon2id hashes them at 64 MiB and 3 passes.
    /// - Sessions lapse after 30 days without use.
    /// - 5 wrong passwords (or setup codes) in 15 minutes lock.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # async fn start() -> Result<(), sqlx::Error> {
    /// let pool = sqlx::PgPool::connect("postgres://localhost/app").await?;
    /// let accounts = sokkel_accounts::postgres::Accounts::<R>::new(pool);
    /// # Ok(()) }
    /// ```
    pub fn new(pool: PgPool) -> Accounts<R> {
        Accounts {
            pool,
            rules: PasswordRules::default(),
            hashing: Hashing::new(HashingPolicy::default()),
            sessions: SessionPolicy::default(),
            sign_in: Arc::new(Lockout::default()),
            claim: Arc::new(Lockout::default()),
            roles: PhantomData,
        }
    }

    /// The same, with these password rules for new passwords.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(pool: sqlx::PgPool) {
    /// use sokkel_accounts::PasswordRules;
    ///
    /// let accounts = sokkel_accounts::postgres::Accounts::<R>::new(pool)
    ///     .with_password_rules(PasswordRules::new(15, 1024));
    /// # }
    /// ```
    pub fn with_password_rules(mut self, rules: PasswordRules) -> Accounts<R> {
        self.rules = rules;
        self
    }

    /// The same, with this policy for the hash of passwords. New passwords
    /// are hashed under it. If a stored hash is
    /// [weaker](HashingPolicy::needs_rehash), the password is hashed again
    /// when its account signs in. The policy also sets how many hashes run
    /// at the same time.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(pool: sqlx::PgPool) {
    /// use sokkel_accounts::HashingPolicy;
    ///
    /// // 128 MiB and 4 passes, at most two at once: 256 MiB at most.
    /// let accounts = sokkel_accounts::postgres::Accounts::<R>::new(pool)
    ///     .with_hashing_policy(HashingPolicy::new(128 * 1024, 4, 1).with_max_concurrent(2));
    /// # }
    /// ```
    pub fn with_hashing_policy(mut self, policy: HashingPolicy) -> Accounts<R> {
        self.hashing = Hashing::new(policy);
        self
    }

    /// The same, with this session policy.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(pool: sqlx::PgPool) {
    /// use std::time::Duration;
    /// use sokkel_accounts::SessionPolicy;
    ///
    /// // Sessions of a back office: an hour idle, a working day at most,
    /// // a write at most once a minute per session.
    /// let accounts = sokkel_accounts::postgres::Accounts::<R>::new(pool).with_session_policy(
    ///     SessionPolicy::new(Duration::from_secs(3600))
    ///         .with_max_age(Duration::from_secs(10 * 3600))
    ///         .with_renew_after(Duration::from_secs(60)),
    /// );
    /// # }
    /// ```
    pub fn with_session_policy(mut self, policy: SessionPolicy) -> Accounts<R> {
        self.sessions = policy;
        self
    }

    /// The same, with this lockout policy for wrong passwords and wrong
    /// setup codes. It drops the counts so far.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(pool: sqlx::PgPool) {
    /// use std::time::Duration;
    /// use sokkel_accounts::LockoutPolicy;
    ///
    /// let accounts = sokkel_accounts::postgres::Accounts::<R>::new(pool)
    ///     .with_lockout_policy(LockoutPolicy::new(10, Duration::from_secs(3600)));
    /// # }
    /// ```
    pub fn with_lockout_policy(mut self, policy: LockoutPolicy) -> Accounts<R> {
        self.sign_in = Arc::new(Lockout::new(policy));
        self.claim = Arc::new(Lockout::new(policy));
        self
    }

    /// The pool that it works on.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(accounts: sokkel_accounts::postgres::Accounts<R>) {
    /// let pool: &sqlx::PgPool = accounts.pool();
    /// # }
    /// ```
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// The rules that new passwords must obey.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(accounts: sokkel_accounts::postgres::Accounts<R>) {
    /// assert_eq!(accounts.password_rules().min_chars(), 10);
    /// # }
    /// ```
    pub fn password_rules(&self) -> PasswordRules {
        self.rules
    }

    /// How passwords are hashed.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(accounts: sokkel_accounts::postgres::Accounts<R>) {
    /// assert_eq!(accounts.hashing_policy().memory_kib(), 64 * 1024);
    /// # }
    /// ```
    pub fn hashing_policy(&self) -> HashingPolicy {
        self.hashing.policy
    }

    /// How long sessions last.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(accounts: sokkel_accounts::postgres::Accounts<R>) {
    /// assert_eq!(accounts.session_policy().idle().as_secs(), 30 * 24 * 3600);
    /// # }
    /// ```
    pub fn session_policy(&self) -> SessionPolicy {
        self.sessions
    }

    /// How many wrong passwords or setup codes lock, and for how long.
    ///
    /// ```no_run
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// # fn f(accounts: sokkel_accounts::postgres::Accounts<R>) {
    /// assert_eq!(accounts.lockout_policy().max_failures(), 5);
    /// # }
    /// ```
    pub fn lockout_policy(&self) -> LockoutPolicy {
        self.sign_in.policy()
    }

    /// Signs a person up: a new account with `roles`, signed in on a
    /// device labelled `label`.
    ///
    /// It refuses with [`Error::BadEmail`], [`Error::WeakPassword`] or
    /// [`Error::EmailTaken`]. The password is hashed under the [hashing
    /// policy](Accounts::with_hashing_policy) before the account is
    /// written, off the async threads.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::{Accounts, Error};
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// let member = RoleSet::new([R::Member]);
    /// let new = accounts.sign_up("ada@example.org", "correct horse", member.clone(), "Firefox").await?;
    /// assert!(accounts.authenticate(new.token.as_str()).await?.is_some());
    ///
    /// let again = accounts.sign_up("ADA@example.org", "another horse", member, "").await;
    /// assert!(matches!(again, Err(Error::EmailTaken)));
    /// # Ok(()) }).await }
    /// ```
    pub async fn sign_up(
        &self,
        email: &str,
        password: &str,
        roles: RoleSet<R>,
        label: &str,
    ) -> Result<NewSession<R>> {
        // Hashed first: a sign-up that waits for its turn holds no
        // connection.
        let (email, hash) = self.checked_and_hashed(email, password).await?;
        let mut conn = self.pool.acquire().await?;
        add_account_and_session(&mut conn, email, &hash, roles, label).await
    }

    /// [`sign_up`](Accounts::sign_up) on the caller's connection, in its
    /// transaction if it has one. Thus the application's own rows for the
    /// account (such as a profile) are written with it or not at all.
    ///
    /// The caller holds the connection while the password is hashed, and
    /// while the sign-up waits for its turn to hash. Many sign-ups at the
    /// same time can thus hold every connection of a pool. If the
    /// application has no rows of its own to write, use
    /// [`sign_up`](Accounts::sign_up), which hashes before it takes a
    /// connection.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::Accounts;
    ///
    /// sqlx::query(
    ///     "create table profiles (account_id uuid primary key references sokkel_accounts (id),
    ///                             display_name text not null)",
    /// )
    /// .execute(&pool)
    /// .await?;
    ///
    /// let accounts = Accounts::<R>::new(pool.clone());
    /// let mut tx = pool.begin().await?;
    /// let new = accounts
    ///     .sign_up_in(&mut tx, "ada@example.org", "correct horse", RoleSet::new([R::Member]), "")
    ///     .await?;
    /// sqlx::query("insert into profiles values ($1, $2)")
    ///     .bind(new.account.id().uuid())
    ///     .bind("Ada")
    ///     .execute(&mut *tx)
    ///     .await?;
    /// tx.commit().await?;
    /// # Ok(()) }).await }
    /// ```
    pub async fn sign_up_in(
        &self,
        conn: &mut PgConnection,
        email: &str,
        password: &str,
        roles: RoleSet<R>,
        label: &str,
    ) -> Result<NewSession<R>> {
        let (email, hash) = self.checked_and_hashed(email, password).await?;
        add_account_and_session(conn, email, &hash, roles, label).await
    }

    /// The email and the hash of the password for a new account, both
    /// checked. It uses no connection.
    async fn checked_and_hashed(&self, email: &str, password: &str) -> Result<(Email, String)> {
        let email = Email::parse(email).map_err(|_| Error::BadEmail)?;
        let password = self.rules.check(password).map_err(Error::WeakPassword)?;
        let hash = self
            .hashing
            .run(move |policy| policy.hash(password.reveal()))
            .await??;
        Ok((email, hash))
    }

    /// Signs a person in with their email and password, on a device
    /// labelled `label`.
    ///
    /// It refuses with [`Error::BadCredentials`] if the email has no
    /// account or the password is wrong. The work is the same for both, so
    /// the answer and its timing do not tell which. Each refusal counts
    /// against the normalized email. At the limit of the lockout policy,
    /// the email is refused with [`Error::LockedOut`], without a check of
    /// the password, until the window has passed. A success clears the
    /// count.
    ///
    /// A sign-in counts from its start until it has its answer. Thus
    /// sign-ins for one email that run at the same time cannot pass the
    /// limit, and the sign-ins above the limit get [`Error::LockedOut`]. A
    /// sign-in that another error stops, such as a database error, does
    /// not count.
    ///
    /// If the stored hash is weaker than the [hashing
    /// policy](Accounts::with_hashing_policy) (made under an earlier one),
    /// a success stores a new hash of the password. Thus existing accounts
    /// move to a stronger policy as they sign in.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use std::time::Duration;
    /// use sokkel_accounts::{LockoutPolicy, RoleSet};
    /// use sokkel_accounts::postgres::{Accounts, Error};
    ///
    /// let accounts = Accounts::<R>::new(pool)
    ///     .with_lockout_policy(LockoutPolicy::new(3, Duration::from_secs(15 * 60)));
    /// accounts.sign_up("ada@example.org", "correct horse", RoleSet::empty(), "").await?;
    ///
    /// let new = accounts.sign_in(" Ada@Example.org", "correct horse", "Phone").await?;
    /// assert_eq!(new.account.email().as_str(), "ada@example.org");
    ///
    /// for _ in 0..3 {
    ///     let wrong = accounts.sign_in("ada@example.org", "wrong horse", "").await;
    ///     assert!(matches!(wrong, Err(Error::BadCredentials)));
    /// }
    /// let locked = accounts.sign_in("ada@example.org", "correct horse", "").await;
    /// assert!(matches!(locked, Err(Error::LockedOut { .. })));
    /// # Ok(()) }).await }
    /// ```
    pub async fn sign_in(&self, email: &str, password: &str, label: &str) -> Result<NewSession<R>> {
        let key = Email::normalize(email);
        // Counted here, before the slow work. A return without an answer
        // takes the count back.
        let attempt = self
            .sign_in
            .attempt(&key)
            .map_err(|retry_after| Error::LockedOut { retry_after })?;
        let found: Option<AccountWithHash> = match Email::parse_stored(email) {
            Ok(email) => {
                sqlx::query_as(
                    "select id, email, roles, created_at, password_hash
                         from sokkel_accounts where email_key = $1",
                )
                .bind(email.normalized())
                .fetch_optional(&self.pool)
                .await?
            }
            Err(_) => None,
        };
        let (row, hash) = match found {
            Some((id, email, roles, created_at, hash)) => {
                (Some((id, email, roles, created_at)), Some(hash))
            }
            None => (None, None),
        };
        let candidate = password.to_owned();
        let (verified, rehashed) = self
            .hashing
            .run(move |policy| {
                let verified = policy.verify_or_dummy(&candidate, hash.as_deref());
                // A weaker hash is replaced while the password is at hand.
                // Failing to hash it leaves the old one, for the next time.
                let rehashed = hash
                    .filter(|old| verified && policy.needs_rehash(old))
                    .and_then(|old| Some((old, policy.hash(&candidate).ok()?)));
                (verified, rehashed)
            })
            .await?;
        let Some(row) = row.filter(|_| verified) else {
            attempt.failed();
            return Err(Error::BadCredentials);
        };
        attempt.succeeded();
        let account = account(row)?;
        if let Some((old, new)) = rehashed {
            // Only over the hash that was verified, so a change made
            // meanwhile is not undone.
            sqlx::query(
                "update sokkel_accounts set password_hash = $1
                 where id = $2 and password_hash = $3",
            )
            .bind(new)
            .bind(account.id.0)
            .bind(old)
            .execute(&self.pool)
            .await?;
        }
        let token = open_session(&self.pool, account.id, label).await?;
        Ok(NewSession { token, account })
    }

    /// The caller that holds `token`. None for a token that is unknown,
    /// signed out, or lapsed under the session policy (a lapsed session is
    /// then deleted). It records a use, which renews the session.
    /// [`check_session`](Self::check_session) asks and records no use.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::Accounts;
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// let new = accounts.sign_up("ada@example.org", "correct horse", RoleSet::new([R::Member]), "").await?;
    /// let caller = accounts.authenticate(new.token.as_str()).await?.expect("signed in");
    /// assert_eq!(caller.account, new.account.id());
    /// assert!(caller.may(R::Member));
    /// assert!(accounts.authenticate("not a token").await?.is_none());
    /// # Ok(()) }).await }
    /// ```
    pub async fn authenticate(&self, token: &str) -> Result<Option<Caller<R>>> {
        let hash = SessionToken::from(token).hash();
        let Some((caller, last_used)) = self.standing(&hash).await? else {
            return Ok(None);
        };
        let now = Utc::now();
        if self.sessions.needs_renewal(last_used, now) {
            sqlx::query(
                "update sokkel_account_sessions set last_used_at = $2
                 where token_hash = $1 and last_used_at < $2",
            )
            .bind(hash.as_bytes().as_slice())
            .bind(now)
            .execute(&self.pool)
            .await?;
        }
        Ok(Some(caller))
    }

    /// The caller that a session token belongs to, as
    /// [`authenticate`](Self::authenticate) answers. But it does not count
    /// as a use of the session: its idle time continues.
    ///
    /// It is for a server that asks again by itself whether a person is
    /// still signed in, such as behind an open WebSocket connection.
    /// Without it, an open connection would keep an unused session alive.
    /// `None` for a token that is unknown, signed out or lapsed. A lapsed
    /// session is deleted.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::Accounts;
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// let new = accounts.sign_up("ada@example.org", "correct horse", RoleSet::new([R::Member]), "").await?;
    /// let caller = accounts.check_session(new.token.as_str()).await?.expect("signed in");
    /// assert_eq!(caller.account, new.account.id());
    /// assert!(caller.may(R::Member));
    /// assert!(accounts.check_session("not a token").await?.is_none());
    /// # Ok(()) }).await }
    /// ```
    pub async fn check_session(&self, token: &str) -> Result<Option<Caller<R>>> {
        let found = self.standing(&SessionToken::from(token).hash()).await?;
        Ok(found.map(|(caller, _)| caller))
    }

    /// The caller of the session under `hash` and when it was last used, or
    /// `None` when there is none or it has lapsed, which deletes it.
    async fn standing(&self, hash: &TokenHash) -> Result<Option<(Caller<R>, DateTime<Utc>)>> {
        let row: Option<SessionRow> = sqlx::query_as(
            "select a.id, a.roles, s.created_at, s.last_used_at
             from sokkel_account_sessions s join sokkel_accounts a on a.id = s.account_id
             where s.token_hash = $1",
        )
        .bind(hash.as_bytes().as_slice())
        .fetch_optional(&self.pool)
        .await?;
        let Some((id, roles, opened, last_used)) = row else {
            return Ok(None);
        };
        if self.sessions.lapsed(opened, last_used, Utc::now()) {
            sqlx::query("delete from sokkel_account_sessions where token_hash = $1")
                .bind(hash.as_bytes().as_slice())
                .execute(&self.pool)
                .await?;
            return Ok(None);
        }
        let caller = Caller {
            account: AccountId(id),
            roles: roles_of(id, &roles)?,
        };
        Ok(Some((caller, last_used)))
    }

    /// Ends the session of `token`. It is not an error if the session has
    /// already ended.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::Accounts;
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// let new = accounts.sign_up("ada@example.org", "correct horse", RoleSet::empty(), "").await?;
    /// accounts.sign_out(new.token.as_str()).await?;
    /// assert!(accounts.authenticate(new.token.as_str()).await?.is_none());
    /// # Ok(()) }).await }
    /// ```
    pub async fn sign_out(&self, token: &str) -> Result<()> {
        sqlx::query("delete from sokkel_account_sessions where token_hash = $1")
            .bind(SessionToken::from(token).hash().as_bytes().as_slice())
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Ends every session of `account`, on every device, and gives how
    /// many ended. It is for a lost phone, or a password that another
    /// person may know.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::Accounts;
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// let laptop = accounts.sign_up("ada@example.org", "correct horse", RoleSet::empty(), "Laptop").await?;
    /// let phone = accounts.sign_in("ada@example.org", "correct horse", "Phone").await?;
    /// assert_eq!(accounts.sign_out_everywhere(laptop.account.id()).await?, 2);
    /// assert!(accounts.authenticate(phone.token.as_str()).await?.is_none());
    /// # Ok(()) }).await }
    /// ```
    pub async fn sign_out_everywhere(&self, account: AccountId) -> Result<u64> {
        let done = sqlx::query("delete from sokkel_account_sessions where account_id = $1")
            .bind(account.0)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected())
    }

    /// The account with this id.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::postgres::{AccountId, Accounts};
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// assert!(accounts.account(AccountId::new(uuid::Uuid::nil())).await?.is_none());
    /// # Ok(()) }).await }
    /// ```
    pub async fn account(&self, id: AccountId) -> Result<Option<Account<R>>> {
        let row: Option<AccountRow> = sqlx::query_as(
            "select id, email, roles, created_at from sokkel_accounts where id = $1",
        )
        .bind(id.0)
        .fetch_optional(&self.pool)
        .await?;
        row.map(account).transpose()
    }

    /// The account with this email, whatever its case.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::{Email, RoleSet};
    /// use sokkel_accounts::postgres::Accounts;
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// accounts.sign_up("Ada@example.org", "correct horse", RoleSet::empty(), "").await?;
    /// let found = accounts.account_by_email(&Email::parse("ada@EXAMPLE.org")?).await?;
    /// assert_eq!(found.map(|a| a.email().as_str().to_owned()).as_deref(), Some("Ada@example.org"));
    /// # Ok(()) }).await }
    /// ```
    pub async fn account_by_email(&self, email: &Email) -> Result<Option<Account<R>>> {
        let row: Option<AccountRow> = sqlx::query_as(
            "select id, email, roles, created_at from sokkel_accounts where email_key = $1",
        )
        .bind(email.normalized())
        .fetch_optional(&self.pool)
        .await?;
        row.map(account).transpose()
    }

    /// Gives `account` the role `role`, and returns its roles after that.
    /// The sessions of the account have it at their next request.
    ///
    /// The application must check who may grant roles before it calls
    /// this.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member, Editor }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member, R::Editor];
    /// #     fn name(self) -> &'static str { match self { R::Member => "member", R::Editor => "editor" } }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::Accounts;
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// let new = accounts.sign_up("ada@example.org", "correct horse", RoleSet::new([R::Member]), "").await?;
    /// let roles = accounts.grant(new.account.id(), R::Editor).await?;
    /// assert_eq!(roles.as_slice(), &[R::Member, R::Editor]);
    /// let caller = accounts.authenticate(new.token.as_str()).await?.expect("signed in");
    /// assert!(caller.may(R::Editor));
    /// # Ok(()) }).await }
    /// ```
    pub async fn grant(&self, account: AccountId, role: R) -> Result<RoleSet<R>> {
        self.change_roles(account, |roles| {
            roles.grant(role);
        })
        .await
    }

    /// Takes the role `role` from `account`, and returns its roles after
    /// that.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member, Editor }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member, R::Editor];
    /// #     fn name(self) -> &'static str { match self { R::Member => "member", R::Editor => "editor" } }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::Accounts;
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// let both = RoleSet::new([R::Member, R::Editor]);
    /// let new = accounts.sign_up("ada@example.org", "correct horse", both, "").await?;
    /// let roles = accounts.revoke(new.account.id(), R::Editor).await?;
    /// assert_eq!(roles.as_slice(), &[R::Member]);
    /// # Ok(()) }).await }
    /// ```
    pub async fn revoke(&self, account: AccountId, role: R) -> Result<RoleSet<R>> {
        self.change_roles(account, |roles| {
            roles.revoke(role);
        })
        .await
    }

    /// Sets all the roles of `account` in one step.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member, Editor }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member, R::Editor];
    /// #     fn name(self) -> &'static str { match self { R::Member => "member", R::Editor => "editor" } }
    /// # }
    /// use sokkel_accounts::RoleSet;
    /// use sokkel_accounts::postgres::Accounts;
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// let new = accounts.sign_up("ada@example.org", "correct horse", RoleSet::new([R::Member]), "").await?;
    /// accounts.set_roles(new.account.id(), RoleSet::new([R::Editor])).await?;
    /// let account = accounts.account(new.account.id()).await?.expect("there");
    /// assert_eq!(account.roles().as_slice(), &[R::Editor]);
    /// # Ok(()) }).await }
    /// ```
    pub async fn set_roles(&self, account: AccountId, roles: RoleSet<R>) -> Result<()> {
        let done = sqlx::query("update sokkel_accounts set roles = $2 where id = $1")
            .bind(account.0)
            .bind(roles.names())
            .execute(&self.pool)
            .await?;
        if done.rows_affected() == 0 {
            return Err(Error::NoSuchAccount);
        }
        Ok(())
    }

    /// Change `account`'s roles with `change`, holding its row meanwhile.
    async fn change_roles(
        &self,
        account: AccountId,
        change: impl FnOnce(&mut RoleSet<R>),
    ) -> Result<RoleSet<R>> {
        let mut tx = self.pool.begin().await?;
        let names: Option<Vec<String>> =
            sqlx::query_scalar("select roles from sokkel_accounts where id = $1 for update")
                .bind(account.0)
                .fetch_optional(&mut *tx)
                .await?;
        let mut roles = roles_of(account.0, &names.ok_or(Error::NoSuchAccount)?)?;
        change(&mut roles);
        sqlx::query("update sokkel_accounts set roles = $2 where id = $1")
            .bind(account.0)
            .bind(roles.names())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(roles)
    }

    /// Whether the installation has been claimed.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// let accounts = sokkel_accounts::postgres::Accounts::<R>::new(pool);
    /// assert!(!accounts.is_claimed().await?);
    /// # Ok(()) }).await }
    /// ```
    pub async fn is_claimed(&self) -> Result<bool> {
        Ok(
            sqlx::query_scalar("select exists (select 1 from sokkel_accounts_claim)")
                .fetch_one(&self.pool)
                .await?,
        )
    }

    /// The first administrator claims a fresh installation with the setup
    /// code `code` (as `typed`). This makes a new account with `roles`,
    /// signed in. It occurs once.
    ///
    /// It refuses with:
    ///
    /// - [`Error::Claimed`] after a claim, whatever the code
    /// - [`Error::BadSetupCode`] for a wrong code. Each wrong code counts
    ///   against one key for the whole server.
    /// - [`Error::TooManyTries`] at the limit of the lockout policy
    /// - the errors of [`sign_up`](Accounts::sign_up) for the email and
    ///   password
    ///
    /// Two claims at the same time are taken in turn. The second finds the
    /// installation claimed.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Admin }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Admin];
    /// #     fn name(self) -> &'static str { "admin" }
    /// # }
    /// use sokkel_accounts::{RoleSet, SetupCode};
    /// use sokkel_accounts::postgres::{Accounts, Error};
    ///
    /// let accounts = Accounts::<R>::new(pool);
    /// let code = SetupCode::new("K7QM-2XPA-9TRD"); // SetupCode::generate(), printed in the log
    /// let admin = RoleSet::new([R::Admin]);
    ///
    /// let wrong = accounts.claim(&code, "guess", "ada@example.org", "correct horse", admin.clone(), "").await;
    /// assert!(matches!(wrong, Err(Error::BadSetupCode)));
    ///
    /// let first = accounts.claim(&code, "k7qm 2xpa 9trd", "ada@example.org", "correct horse", admin.clone(), "").await?;
    /// assert!(first.account.roles().contains(R::Admin));
    /// assert!(accounts.is_claimed().await?);
    ///
    /// let second = accounts.claim(&code, "K7QM-2XPA-9TRD", "eve@example.org", "correct horse", admin, "").await;
    /// assert!(matches!(second, Err(Error::Claimed)));
    /// # Ok(()) }).await }
    /// ```
    pub async fn claim(
        &self,
        code: &SetupCode,
        typed: &str,
        email: &str,
        password: &str,
        roles: RoleSet<R>,
        label: &str,
    ) -> Result<NewSession<R>> {
        if self.is_claimed().await? {
            return Err(Error::Claimed);
        }
        let attempt = self
            .claim
            .attempt(CLAIM_KEY)
            .map_err(|retry_after| Error::TooManyTries { retry_after })?;
        if !code.matches(typed) {
            attempt.failed();
            return Err(Error::BadSetupCode);
        }
        // A right code is not a failure, and it does not clear the count.
        drop(attempt);
        let (email, hash) = self.checked_and_hashed(email, password).await?;
        let mut tx = self.pool.begin().await?;
        // Two claims at once: the second waits here until the first
        // commits, then finds the installation claimed.
        sqlx::query("lock table sokkel_accounts_claim in exclusive mode")
            .execute(&mut *tx)
            .await?;
        let claimed: bool =
            sqlx::query_scalar("select exists (select 1 from sokkel_accounts_claim)")
                .fetch_one(&mut *tx)
                .await?;
        if claimed {
            return Err(Error::Claimed);
        }
        let account = add_account(&mut tx, email, &hash, roles).await?;
        sqlx::query("insert into sokkel_accounts_claim (account_id) values ($1)")
            .bind(account.id.0)
            .execute(&mut *tx)
            .await?;
        let token = open_session(&mut *tx, account.id, label).await?;
        tx.commit().await?;
        Ok(NewSession { token, account })
    }

    /// Deletes the sessions that have lapsed under the session policy, and
    /// gives how many. A lapsed session is refused whether or not it was
    /// deleted, so this only keeps the table small. Run it from time to
    /// time, such as daily from a scheduled job.
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    /// # sokkel_accounts::doc_support::with_database(|pool| async move {
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum R { Member }
    /// # impl sokkel_accounts::Role for R {
    /// #     const ALL: &'static [R] = &[R::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// let accounts = sokkel_accounts::postgres::Accounts::<R>::new(pool);
    /// assert_eq!(accounts.sweep_sessions().await?, 0);
    /// # Ok(()) }).await }
    /// ```
    pub async fn sweep_sessions(&self) -> Result<u64> {
        let now = Utc::now();
        // No session is older than 1970, so a time before it (or before all
        // that chrono and Postgres can hold) sweeps nothing.
        let ago = |d: Duration| {
            TimeDelta::from_std(d)
                .ok()
                .and_then(|d| now.checked_sub_signed(d))
                .unwrap_or(DateTime::UNIX_EPOCH)
                .max(DateTime::UNIX_EPOCH)
        };
        let done = sqlx::query(
            "delete from sokkel_account_sessions
             where last_used_at < $1 or ($2::timestamptz is not null and created_at < $2)",
        )
        .bind(ago(self.sessions.idle()))
        .bind(self.sessions.max_age().map(ago))
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected())
    }
}

/// The claim lockout's one key: wrong codes count for the whole server.
const CLAIM_KEY: &str = "claim";

/// Insert a new account and open its first session, both or neither.
async fn add_account_and_session<R: Role>(
    conn: &mut PgConnection,
    email: Email,
    hash: &str,
    roles: RoleSet<R>,
    label: &str,
) -> Result<NewSession<R>> {
    let mut tx = conn.begin().await?;
    let account = add_account(&mut tx, email, hash, roles).await?;
    let token = open_session(&mut *tx, account.id, label).await?;
    tx.commit().await?;
    Ok(NewSession { token, account })
}

/// Insert a new account; [`Error::EmailTaken`] when its email has one.
async fn add_account<R: Role>(
    conn: &mut PgConnection,
    email: Email,
    hash: &str,
    roles: RoleSet<R>,
) -> Result<Account<R>> {
    let id = AccountId(Uuid::now_v7());
    let created_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "insert into sokkel_accounts (id, email, email_key, password_hash, roles)
         values ($1, $2, $3, $4, $5)
         on conflict (email_key) do nothing
         returning created_at",
    )
    .bind(id.0)
    .bind(email.as_str())
    .bind(email.normalized())
    .bind(hash)
    .bind(roles.names())
    .fetch_optional(&mut *conn)
    .await?;
    let created_at = created_at.ok_or(Error::EmailTaken)?;
    Ok(Account {
        id,
        email,
        roles,
        created_at,
    })
}

/// A new session for `account` on a device labelled `label`; its token.
async fn open_session(
    db: impl PgExecutor<'_>,
    account: AccountId,
    label: &str,
) -> Result<SessionToken> {
    let token = SessionToken::generate();
    sqlx::query(
        "insert into sokkel_account_sessions (token_hash, account_id, label, created_at, last_used_at)
         values ($1, $2, $3, $4, $4)",
    )
    .bind(token.hash().as_bytes().as_slice())
    .bind(account.0)
    .bind(session::label(label))
    .bind(Utc::now())
    .execute(db)
    .await?;
    Ok(token)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_more_hashes_run_at_once_than_the_policy_allows() {
        let hashing = Hashing::new(HashingPolicy::new(8 * 1024, 1, 1).with_max_concurrent(2));
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let (hashing, running, most) = (hashing.clone(), running.clone(), most.clone());
                tokio::spawn(async move {
                    hashing
                        .run(move |policy| {
                            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                            most.fetch_max(now, Ordering::SeqCst);
                            let hashed = policy.hash("correct horse");
                            std::thread::sleep(Duration::from_millis(20));
                            running.fetch_sub(1, Ordering::SeqCst);
                            hashed
                        })
                        .await
                })
            })
            .collect();
        for task in tasks {
            assert!(task.await.unwrap().unwrap().is_ok());
        }
        assert_eq!(most.load(Ordering::SeqCst), 2);
        assert_eq!(hashing.permits.available_permits(), 2);
    }

    #[tokio::test]
    async fn a_turn_is_held_until_the_work_is_done_even_if_no_one_waits() {
        let hashing = Hashing::new(HashingPolicy::default().with_max_concurrent(1));
        let (started, wait) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let run = hashing.run(move |_| {
            let _ = started.send(());
            let _ = held.recv();
        });
        let abandoned = tokio::time::timeout(Duration::from_millis(50), run).await;
        assert!(abandoned.is_err());
        wait.recv().unwrap();
        assert_eq!(hashing.permits.available_permits(), 0);
        release.send(()).unwrap();
        let turn = tokio::time::timeout(Duration::from_secs(5), hashing.permits.acquire()).await;
        assert!(turn.is_ok());
    }
}
