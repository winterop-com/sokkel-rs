//! The books in Postgres. It records entries in the caller's transaction,
//! idempotent on their keys, and reads balances, statements and entries
//! back.
//!
//! [`MIGRATOR`] makes the two tables that hold the books:
//!
//! - `sokkel_ledger_entries`: an entry's id, kind, idempotency key, the
//!   entry that it reverses, its notes as JSON, when it happened and when
//!   it was written.
//! - `sokkel_ledger_postings`: the postings of an entry, each with the key
//!   of its account, its currency and its amount in minor units.
//!
//! The database also keeps the rules:
//!
//! - At commit, a deferred trigger refuses an entry whose postings do not
//!   sum to zero in each currency.
//! - Postings cannot be added to an entry that another transaction wrote,
//!   and cannot have another date than their entry.
//! - The rows of both tables cannot be updated or deleted.
//!
//! Every function takes what sqlx can run a query on: `&PgPool`,
//! `&mut PgConnection`, or `&mut *tx` for the caller's open transaction.
//! In a transaction, an entry is in the books exactly when the business
//! change that needs it commits.
//!
//! ```
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
//! # sokkel_ledger::doc_support::with_database(|pool| async move {
//! use sokkel_ledger::{Entry, Posting, postgres};
//! use sokkel_money::{Currency, Money};
//!
//! let eur = Currency::parse("EUR")?;
//! let sale: Entry<String, String> = Entry::new("sale".to_owned(), [
//!     Posting::new("buyer".to_owned(), Money::new(-4_000, eur)),
//!     Posting::new("revenue".to_owned(), Money::new(4_000, eur)),
//! ])?
//! .with_idempotency_key("order:1");
//!
//! let mut tx = pool.begin().await?;
//! // ... the order's own changes, in `tx` ...
//! let recorded = postgres::record(&mut *tx, &sale).await?;
//! tx.commit().await?;
//!
//! // A retry adds nothing, and says which entry is there.
//! assert_eq!(postgres::record(&pool, &sale).await?, postgres::Recorded::Duplicate(recorded.id()));
//! assert_eq!(postgres::balance(&pool, &"revenue".to_owned(), eur).await?, Money::new(4_000, eur));
//! # Ok(()) }).await }
//! ```

mod migrate;

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use chrono::{DateTime, SubsecRound, Utc};
use sokkel_money::{Currency, Money};
use sqlx::types::Json;
use sqlx::{Acquire, PgExecutor, Postgres, Row};
use uuid::Uuid;

pub use migrate::{MIGRATIONS_TABLE, MIGRATOR};

use crate::{
    AccountKey, Balance, Entry, EntryId, EntryKind, Posting, Statement, StatementLine, StoredEntry,
};

/// What can go wrong when you record or read the books.
///
/// ```
/// use sokkel_ledger::EntryId;
/// use sokkel_ledger::postgres::Error;
///
/// let error = Error::NotFound(EntryId::new(uuid::Uuid::nil()));
/// assert_eq!(error.to_string(), "no ledger entry 00000000-0000-0000-0000-000000000000");
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The database refused or could not be reached.
    Database(sqlx::Error),
    /// The migrations could not be applied.
    Migrate(sqlx::migrate::MigrateError),
    /// An entry was recorded with the idempotency key of a different entry
    /// that is already in the books. This is a bug in the caller, which
    /// used a key again.
    KeyReused {
        /// The key.
        key: String,
        /// The entry that has it.
        existing: EntryId,
    },
    /// No entry has the id.
    NotFound(EntryId),
    /// A balance is past what `i64` holds, in minor units. That is more
    /// than any real books hold, so it shows that some postings are wrong.
    Overflow,
    /// Something in the books that the program's types do not read. It is
    /// an account key that [`AccountKey::from_key`] refuses, a kind that
    /// [`EntryKind::from_name`] refuses, or a currency that is not one.
    Unreadable {
        /// What it is: `account`, `kind`, `currency` or `entry`.
        what: &'static str,
        /// The value as stored.
        value: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Database(e) => write!(f, "database: {e}"),
            Error::Migrate(e) => write!(f, "migrating the ledger tables: {e}"),
            Error::KeyReused { key, existing } => write!(
                f,
                "idempotency key `{key}` belongs to a different ledger entry, {existing}"
            ),
            Error::NotFound(id) => write!(f, "no ledger entry {id}"),
            Error::Overflow => write!(f, "a ledger balance is past what i64 holds"),
            Error::Unreadable { what, value } => {
                write!(
                    f,
                    "the ledger holds the {what} `{value}`, which the program does not read"
                )
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Database(e) => Some(e),
            Error::Migrate(e) => Some(e),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        Error::Database(e)
    }
}

impl From<sqlx::migrate::MigrateError> for Error {
    fn from(e: sqlx::migrate::MigrateError) -> Self {
        Error::Migrate(e)
    }
}

/// What the record of an entry did.
///
/// ```
/// use sokkel_ledger::EntryId;
/// use sokkel_ledger::postgres::Recorded;
///
/// let id = EntryId::new(uuid::Uuid::nil());
/// assert_eq!(Recorded::New(id).id(), id);
/// assert!(Recorded::Duplicate(id).is_duplicate());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recorded {
    /// A new entry, with its id.
    New(EntryId),
    /// Nothing was added: the same entry was recorded before with the same
    /// idempotency key. This is its id.
    Duplicate(EntryId),
}

impl Recorded {
    /// The id of the entry in the books: the new one, or the one that was
    /// already there.
    ///
    /// ```
    /// # use sokkel_ledger::{EntryId, postgres::Recorded};
    /// let id = EntryId::new(uuid::Uuid::nil());
    /// assert_eq!(Recorded::Duplicate(id).id(), id);
    /// ```
    pub fn id(self) -> EntryId {
        match self {
            Recorded::New(id) | Recorded::Duplicate(id) => id,
        }
    }

    /// Whether the entry was already there and nothing was added.
    ///
    /// ```
    /// # use sokkel_ledger::{EntryId, postgres::Recorded};
    /// assert!(!Recorded::New(EntryId::new(uuid::Uuid::nil())).is_duplicate());
    /// ```
    pub fn is_duplicate(self) -> bool {
        matches!(self, Recorded::Duplicate(_))
    }
}

/// Write `entry` into the books, in one statement.
///
/// `conn` is anything that sqlx takes a connection from:
///
/// - `&mut *tx` for the caller's open transaction. The entry then commits
///   or rolls back with the change that needs it.
/// - `&mut PgConnection`.
/// - `&PgPool` for an entry on its own.
///
/// With an idempotency key, at most one entry is recorded per key. If one
/// is there, nothing is added and [`Recorded::Duplicate`] gives its id.
/// Thus a retry of a request is safe.
///
/// A different entry under the same key is refused as
/// [`Error::KeyReused`]. It is different if it has another kind, other
/// postings, notes or reversed entry, or another time where one is given.
/// Two transactions can record the same key at the same time: the second
/// waits for the first to end.
///
/// Without a time, the entry happened at the database's `now()`, the start
/// of its transaction. A time is kept to the microsecond, as Postgres
/// keeps it. Finer parts are cut off.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_ledger::doc_support::with_database(|pool| async move {
/// use sokkel_ledger::postgres::{self, Error, Recorded};
/// use sokkel_ledger::{Entry, Posting};
/// use sokkel_money::{Currency, Money};
///
/// let usd = Currency::parse("USD")?;
/// let deposit = |minor| -> Result<Entry<String, String>, sokkel_ledger::EntryError> {
///     Ok(Entry::new("deposit".to_owned(), [
///         Posting::new("bank".to_owned(), Money::new(minor, usd)),
///         Posting::new("owner".to_owned(), Money::new(-minor, usd)),
///     ])?
///     .with_idempotency_key("deposit:2027-01"))
/// };
///
/// let first = postgres::record(&pool, &deposit(10_000)?).await?;
/// assert!(matches!(first, Recorded::New(_)));
/// assert_eq!(postgres::record(&pool, &deposit(10_000)?).await?, Recorded::Duplicate(first.id()));
/// assert!(matches!(postgres::record(&pool, &deposit(20_000)?).await, Err(Error::KeyReused { .. })));
/// # Ok(()) }).await }
/// ```
pub async fn record<'c, A, K>(
    conn: impl Acquire<'c, Database = Postgres>,
    entry: &Entry<A, K>,
) -> Result<Recorded, Error>
where
    A: AccountKey,
    K: EntryKind,
{
    let mut conn = conn.acquire().await?;
    let id = Uuid::now_v7();
    let (accounts, currencies, amounts) = columns(entry);
    // Postgres keeps microseconds: compare and write the time as kept.
    let time = entry.time().map(|t| t.trunc_subsecs(6));
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "WITH e AS (
             INSERT INTO sokkel_ledger_entries (id, kind, idempotency_key, reverses, metadata, at)
             VALUES ($1, $2, $3, $4, $5, coalesce($6, now()))
             ON CONFLICT (idempotency_key) DO NOTHING
             RETURNING id, at
         ), p AS (
             INSERT INTO sokkel_ledger_postings (entry_id, line, account, currency, amount, at)
             SELECT e.id, t.line::integer, t.account, t.currency, t.amount, e.at
             FROM e, unnest($7::text[], $8::text[], $9::bigint[])
                 WITH ORDINALITY AS t (account, currency, amount, line)
         )
         SELECT id FROM e",
    )
    .bind(id)
    .bind(entry.kind().name())
    .bind(entry.idempotency_key())
    .bind(entry.reverses().map(EntryId::uuid))
    .bind(Json(entry.metadata()))
    .bind(time)
    .bind(&accounts)
    .bind(&currencies)
    .bind(&amounts)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = inserted {
        return Ok(Recorded::New(EntryId::new(id)));
    }
    // Only a conflict on the idempotency key inserts nothing.
    let key = entry.idempotency_key().unwrap_or_default();
    let row = sqlx::query(
        "SELECT e.id, e.kind, e.reverses, e.metadata, e.at,
                array_agg(p.account ORDER BY p.line) AS accounts,
                array_agg(p.currency ORDER BY p.line) AS currencies,
                array_agg(p.amount ORDER BY p.line) AS amounts
         FROM sokkel_ledger_entries e JOIN sokkel_ledger_postings p ON p.entry_id = e.id
         WHERE e.idempotency_key = $1
         GROUP BY e.id",
    )
    .bind(key)
    .fetch_one(&mut *conn)
    .await?;
    let existing = EntryId::new(row.try_get("id")?);
    let Json(metadata): Json<BTreeMap<String, String>> = row.try_get("metadata")?;
    let same = row.try_get::<String, _>("kind")? == entry.kind().name()
        && row.try_get::<Option<Uuid>, _>("reverses")? == entry.reverses().map(EntryId::uuid)
        && &metadata == entry.metadata()
        && time.is_none_or(|t| {
            row.try_get::<DateTime<Utc>, _>("at")
                .is_ok_and(|at| at == t)
        })
        && row.try_get::<Vec<String>, _>("accounts")? == accounts
        && row.try_get::<Vec<String>, _>("currencies")? == currencies
        && row.try_get::<Vec<i64>, _>("amounts")? == amounts;
    if same {
        Ok(Recorded::Duplicate(existing))
    } else {
        Err(Error::KeyReused {
            key: key.to_owned(),
            existing,
        })
    }
}

/// An entry's postings as three columns: account keys, currency codes and
/// amounts.
fn columns<A: AccountKey, K>(entry: &Entry<A, K>) -> (Vec<String>, Vec<String>, Vec<i64>) {
    let postings = entry.postings();
    (
        postings
            .iter()
            .map(|p| p.account.key().into_owned())
            .collect(),
        postings
            .iter()
            .map(|p| p.amount.currency.code().to_owned())
            .collect(),
        postings.iter().map(|p| p.amount.minor).collect(),
    )
}

/// The entry `id`, if the books hold it, with its postings in order.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_ledger::doc_support::with_database(|pool| async move {
/// use sokkel_ledger::{Entry, Posting, postgres};
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let fee: Entry<String, String> = Entry::new("fee".to_owned(), [
///     Posting::new("buyer".to_owned(), Money::new(-250, eur)),
///     Posting::new("fees".to_owned(), Money::new(250, eur)),
/// ])?
/// .with_metadata("invoice", "42");
/// let id = postgres::record(&pool, &fee).await?.id();
///
/// let stored = postgres::entry::<String, String>(&pool, id).await?.expect("it is there");
/// assert_eq!(stored.entry.postings(), fee.postings());
/// assert_eq!(stored.entry.metadata()["invoice"], "42");
/// assert!(stored.entry.time().is_some());
/// # Ok(()) }).await }
/// ```
pub async fn entry<'e, A, K>(
    executor: impl PgExecutor<'e>,
    id: EntryId,
) -> Result<Option<StoredEntry<A, K>>, Error>
where
    A: AccountKey,
    K: EntryKind,
{
    let Some(row) = sqlx::query(
        "SELECT e.kind, e.idempotency_key, e.reverses, e.metadata, e.at, e.recorded_at,
                array_agg(p.account ORDER BY p.line) AS accounts,
                array_agg(p.currency ORDER BY p.line) AS currencies,
                array_agg(p.amount ORDER BY p.line) AS amounts
         FROM sokkel_ledger_entries e JOIN sokkel_ledger_postings p ON p.entry_id = e.id
         WHERE e.id = $1
         GROUP BY e.id",
    )
    .bind(id.uuid())
    .fetch_optional(executor)
    .await?
    else {
        return Ok(None);
    };
    let accounts: Vec<String> = row.try_get("accounts")?;
    let currencies: Vec<String> = row.try_get("currencies")?;
    let amounts: Vec<i64> = row.try_get("amounts")?;
    let postings = accounts
        .iter()
        .zip(&currencies)
        .zip(amounts)
        .map(|((account, currency), minor)| {
            Ok(Posting::new(
                read_account(account)?,
                Money::new(minor, read_currency(currency)?),
            ))
        })
        .collect::<Result<Vec<Posting<A>>, Error>>()?;
    let Json(metadata): Json<BTreeMap<String, String>> = row.try_get("metadata")?;
    let entry = Entry::read_back(
        read_kind(&row.try_get::<String, _>("kind")?)?,
        postings,
        row.try_get("idempotency_key")?,
        row.try_get("at")?,
        metadata,
        row.try_get::<Option<Uuid>, _>("reverses")?
            .map(EntryId::new),
    )
    .map_err(|e| Error::Unreadable {
        what: "entry",
        value: format!("{id}: {e}"),
    })?;
    Ok(Some(StoredEntry {
        id,
        recorded_at: row.try_get("recorded_at")?,
        entry,
    }))
}

/// Undo the whole entry `id`. It records an entry of `kind` with every
/// posting negated, marked as reversing the entry. It is recorded under
/// `idempotency_key`, so that a retry does not reverse the entry twice. If
/// the books hold no such entry, it is refused as [`Error::NotFound`].
///
/// Nothing prevents a second reversal under another key. If a program must
/// reverse an entry at most once, use a key made from the entry's id, as
/// below. To undo part of an entry, record an entry of the part with
/// [`Entry::with_reverses`].
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_ledger::doc_support::with_database(|pool| async move {
/// use sokkel_ledger::{Entry, Posting, postgres};
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let account = |name: &str| name.to_owned();
/// let mistake: Entry<String, String> = Entry::new("sale".to_owned(), [
///     Posting::new(account("buyer"), Money::new(-9_900, eur)),
///     Posting::new(account("revenue"), Money::new(9_900, eur)),
/// ])?;
/// let id = postgres::record(&pool, &mistake).await?.id();
///
/// let key = format!("void:{id}");
/// let undone = postgres::reverse::<String, String>(&pool, id, "void".to_owned(), &key).await?;
/// let again = postgres::reverse::<String, String>(&pool, id, "void".to_owned(), &key).await?;
/// assert_eq!(again.id(), undone.id());
/// assert_eq!(postgres::balance(&pool, &account("revenue"), eur).await?, Money::new(0, eur));
/// # Ok(()) }).await }
/// ```
pub async fn reverse<'c, A, K>(
    conn: impl Acquire<'c, Database = Postgres>,
    id: EntryId,
    kind: K,
    idempotency_key: impl Into<String>,
) -> Result<Recorded, Error>
where
    A: AccountKey + Clone,
    K: EntryKind,
{
    let mut conn = conn.acquire().await?;
    let stored = entry::<A, K>(&mut *conn, id)
        .await?
        .ok_or(Error::NotFound(id))?;
    let reversal = stored.reversal(kind).with_idempotency_key(idempotency_key);
    record(&mut *conn, &reversal).await
}

/// What `account` holds in `currency`: the sum of every posting to it.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_ledger::doc_support::with_database(|pool| async move {
/// use sokkel_ledger::postgres;
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// // An account nothing was posted to holds nothing.
/// assert_eq!(postgres::balance(&pool, &"nobody".to_owned(), eur).await?, Money::new(0, eur));
/// # Ok(()) }).await }
/// ```
pub async fn balance<'e, A: AccountKey>(
    executor: impl PgExecutor<'e>,
    account: &A,
    currency: Currency,
) -> Result<Money, Error> {
    let minor: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(amount), 0)::bigint FROM sokkel_ledger_postings
         WHERE account = $1 AND currency = $2",
    )
    .bind(account.key().as_ref())
    .bind(currency.code())
    .fetch_one(executor)
    .await?;
    Ok(Money::new(minor, currency))
}

/// What `account` held in `currency` at `time`: the sum of every posting
/// to it from entries that happened at that time or before.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_ledger::doc_support::with_database(|pool| async move {
/// use chrono::{TimeZone, Utc};
/// use sokkel_ledger::{Entry, Posting, postgres};
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let day = |d| Utc.with_ymd_and_hms(2027, 3, d, 12, 0, 0).unwrap();
/// let paid: Entry<String, String> = Entry::new("sale".to_owned(), [
///     Posting::new("cash".to_owned(), Money::new(5_000, eur)),
///     Posting::new("revenue".to_owned(), Money::new(-5_000, eur)),
/// ])?
/// .with_time(day(2));
/// postgres::record(&pool, &paid).await?;
///
/// let cash = "cash".to_owned();
/// assert_eq!(postgres::balance_as_of(&pool, &cash, eur, day(1)).await?, Money::new(0, eur));
/// assert_eq!(postgres::balance_as_of(&pool, &cash, eur, day(2)).await?, Money::new(5_000, eur));
/// # Ok(()) }).await }
/// ```
pub async fn balance_as_of<'e, A: AccountKey>(
    executor: impl PgExecutor<'e>,
    account: &A,
    currency: Currency,
    time: DateTime<Utc>,
) -> Result<Money, Error> {
    let minor: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(amount), 0)::bigint FROM sokkel_ledger_postings
         WHERE account = $1 AND currency = $2 AND at <= $3",
    )
    .bind(account.key().as_ref())
    .bind(currency.code())
    .bind(time)
    .fetch_one(executor)
    .await?;
    Ok(Money::new(minor, currency))
}

/// Every balance that is not zero, of the accounts whose keys start with
/// `prefix` (all accounts, for `""`). Balances are per currency, ordered
/// by key and then currency.
///
/// One query sums them. Use it for a trial balance, or to see who is owed
/// what. Over all accounts, the balances in each currency sum to zero.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_ledger::doc_support::with_database(|pool| async move {
/// use sokkel_ledger::{Entry, Posting, postgres};
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let sale: Entry<String, String> = Entry::new("sale".to_owned(), [
///     Posting::new("buyer".to_owned(), Money::new(-1_000, eur)),
///     Posting::new("seller:1".to_owned(), Money::new(600, eur)),
///     Posting::new("seller:2".to_owned(), Money::new(400, eur)),
/// ])?;
/// postgres::record(&pool, &sale).await?;
///
/// let owed = postgres::balances::<String>(&pool, "seller:").await?;
/// let owed: Vec<(&str, i64)> = owed.iter().map(|b| (b.account.as_str(), b.amount.minor)).collect();
/// assert_eq!(owed, [("seller:1", 600), ("seller:2", 400)]);
/// # Ok(()) }).await }
/// ```
pub async fn balances<'e, A: AccountKey>(
    executor: impl PgExecutor<'e>,
    prefix: &str,
) -> Result<Vec<Balance<A>>, Error> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT account, currency, sum(amount)::bigint FROM sokkel_ledger_postings
         WHERE starts_with(account, $1)
         GROUP BY account, currency HAVING sum(amount) <> 0
         ORDER BY account, currency",
    )
    .bind(prefix)
    .fetch_all(executor)
    .await?;
    rows.into_iter()
        .map(|(account, currency, minor)| {
            Ok(Balance {
                account: read_account(&account)?,
                amount: Money::new(minor, read_currency(&currency)?),
            })
        })
        .collect()
}

/// The statement of `account` in `currency` over `span`. It has the
/// balance before the span, every posting in it with the balance after
/// each, and the balance at its end. The span includes its start, but not
/// its end. One query reads it, so it is consistent.
///
/// ```
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
/// # sokkel_ledger::doc_support::with_database(|pool| async move {
/// use chrono::{TimeZone, Utc};
/// use sokkel_ledger::{Entry, Posting, postgres};
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let day = |d| Utc.with_ymd_and_hms(2027, 5, d, 9, 0, 0).unwrap();
/// let wallet = "wallet:7".to_owned();
/// for (d, minor) in [(1, 2_000), (3, -500), (9, 1_000)] {
///     let entry: Entry<String, String> = Entry::new("move".to_owned(), [
///         Posting::new(wallet.clone(), Money::new(minor, eur)),
///         Posting::new("bank".to_owned(), Money::new(-minor, eur)),
///     ])?
///     .with_time(day(d));
///     postgres::record(&pool, &entry).await?;
/// }
///
/// let s = postgres::statement::<String, String>(&pool, &wallet, eur, day(2)..day(9)).await?;
/// assert_eq!(s.opening, Money::new(2_000, eur));
/// assert_eq!(s.lines.len(), 1, "the 9th is the end, not in the span");
/// assert_eq!((s.lines[0].amount.minor, s.lines[0].balance.minor), (-500, 1_500));
/// assert_eq!(s.closing, Money::new(1_500, eur));
/// # Ok(()) }).await }
/// ```
pub async fn statement<'e, A, K>(
    executor: impl PgExecutor<'e>,
    account: &A,
    currency: Currency,
    span: Range<DateTime<Utc>>,
) -> Result<Statement<A, K>, Error>
where
    A: AccountKey + Clone,
    K: EntryKind,
{
    type Row = (
        i64,
        Option<Uuid>,
        Option<String>,
        Option<DateTime<Utc>>,
        Option<i64>,
        Option<Json<BTreeMap<String, String>>>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "WITH opening AS (
             SELECT coalesce(sum(amount), 0)::bigint AS amount FROM sokkel_ledger_postings
             WHERE account = $1 AND currency = $2 AND at < $3
         ), lines AS (
             SELECT p.entry_id, p.line, e.kind, p.at, p.amount, e.metadata
             FROM sokkel_ledger_postings p JOIN sokkel_ledger_entries e ON e.id = p.entry_id
             WHERE p.account = $1 AND p.currency = $2 AND p.at >= $3 AND p.at < $4
         )
         SELECT o.amount, l.entry_id, l.kind, l.at, l.amount, l.metadata
         FROM opening o LEFT JOIN lines l ON true
         ORDER BY l.at, l.entry_id, l.line",
    )
    .bind(account.key().as_ref())
    .bind(currency.code())
    .bind(span.start)
    .bind(span.end)
    .fetch_all(executor)
    .await?;
    let opening = rows.first().map_or(0, |row| row.0);
    let mut balance = opening;
    let mut lines = Vec::new();
    for (_, entry, kind, time, amount, metadata) in rows {
        let (Some(entry), Some(kind), Some(time), Some(amount), Some(Json(metadata))) =
            (entry, kind, time, amount, metadata)
        else {
            continue; // no postings in the span
        };
        balance = balance.checked_add(amount).ok_or(Error::Overflow)?;
        lines.push(StatementLine {
            entry: EntryId::new(entry),
            kind: read_kind(&kind)?,
            time,
            amount: Money::new(amount, currency),
            balance: Money::new(balance, currency),
            metadata,
        });
    }
    Ok(Statement {
        account: account.clone(),
        span,
        opening: Money::new(opening, currency),
        lines,
        closing: Money::new(balance, currency),
    })
}

fn read_account<A: AccountKey>(key: &str) -> Result<A, Error> {
    A::from_key(key).ok_or_else(|| Error::Unreadable {
        what: "account",
        value: key.to_owned(),
    })
}

fn read_kind<K: EntryKind>(name: &str) -> Result<K, Error> {
    K::from_name(name).ok_or_else(|| Error::Unreadable {
        what: "kind",
        value: name.to_owned(),
    })
}

fn read_currency(code: &str) -> Result<Currency, Error> {
    Currency::parse(code).map_err(|_| Error::Unreadable {
        what: "currency",
        value: code.to_owned(),
    })
}
