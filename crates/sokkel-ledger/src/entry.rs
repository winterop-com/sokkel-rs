//! Postings and balanced entries.

use std::collections::BTreeMap;
use std::fmt;

use chrono::{DateTime, Utc};
use sokkel_money::{Currency, Money};
use uuid::Uuid;

/// One line of an entry: an amount into an account, or out of it.
///
/// The sign is the direction. A positive amount moved into the account, a
/// negative one out of it. The program knows whether a balance means money
/// held or money owed.
///
/// ```
/// use sokkel_ledger::Posting;
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let line = Posting::new("cash", Money::new(-2_500, eur));
/// assert_eq!(line.account, "cash");
/// assert!(line.amount.is_negative());
/// # Ok::<(), sokkel_money::NotACurrency>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Posting<A> {
    /// The account that the amount moved into or out of.
    pub account: A,
    /// What moved: positive into the account, negative out of it.
    pub amount: Money,
}

impl<A> Posting<A> {
    /// `amount` into `account` (out of it, when negative).
    ///
    /// ```
    /// use sokkel_ledger::Posting;
    /// use sokkel_money::{Currency, Money};
    ///
    /// let nok = Currency::parse("NOK")?;
    /// let line = Posting::new("revenue".to_owned(), Money::new(9_900, nok));
    /// assert_eq!(line.amount.minor, 9_900);
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn new(account: A, amount: Money) -> Posting<A> {
        Posting { account, amount }
    }

    /// The same posting in the other direction, which undoes it.
    ///
    /// ```
    /// use sokkel_ledger::Posting;
    /// use sokkel_money::{Currency, Money};
    ///
    /// let usd = Currency::parse("USD")?;
    /// let line = Posting::new("cash", Money::new(100, usd));
    /// assert_eq!(line.negated(), Posting::new("cash", Money::new(-100, usd)));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn negated(self) -> Posting<A> {
        Posting {
            account: self.account,
            amount: self.amount.negated(),
        }
    }
}

/// Why postings do not make an entry.
///
/// Each is a bug in the program that built them, not a request to refuse.
/// The books are never written out of balance.
///
/// ```
/// use sokkel_ledger::{Entry, EntryError, Posting};
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let lopsided = [
///     Posting::new("cash", Money::new(-1_000, eur)),
///     Posting::new("revenue", Money::new(990, eur)),
/// ];
/// let error = Entry::new("sale", lopsided).unwrap_err();
/// assert_eq!(error, EntryError::Unbalanced { currency: eur, sum: -10 });
/// assert_eq!(error.to_string(), "the EUR postings sum to -10 minor units, not zero");
/// # Ok::<(), sokkel_money::NotACurrency>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryError {
    /// There were no postings. An entry must move something.
    NoPostings,
    /// A posting of nothing, at `line` (from 1). Leave it out instead.
    ZeroPosting {
        /// Its place among the postings, from 1.
        line: usize,
    },
    /// A posting of `i64::MIN` minor units, at `line` (from 1). It is the
    /// one amount with no negation, so no entry could reverse it.
    OutOfRange {
        /// Its place among the postings, from 1.
        line: usize,
    },
    /// The postings in `currency` do not sum to zero.
    Unbalanced {
        /// The currency that does not balance. If several do not, it is
        /// the first, by code.
        currency: Currency,
        /// What its postings sum to, in minor units: how much more moved
        /// in than out. It is wider than `i64`, so it is exact.
        sum: i128,
    },
}

impl fmt::Display for EntryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EntryError::NoPostings => write!(f, "an entry needs postings"),
            EntryError::ZeroPosting { line } => write!(f, "posting {line} moves nothing"),
            EntryError::OutOfRange { line } => {
                write!(
                    f,
                    "posting {line} is i64::MIN minor units, which has no negation"
                )
            }
            EntryError::Unbalanced { currency, sum } => write!(
                f,
                "the {currency} postings sum to {sum} minor units, not zero"
            ),
        }
    }
}

impl std::error::Error for EntryError {}

/// Whether `postings` make a balanced entry. There must be at least one.
/// None can be zero, or `i64::MIN`, which no entry could reverse. In each
/// currency they must sum to zero.
///
/// [`Entry::new`] does the same check. This function is for postings that
/// are built before an entry is made of them.
///
/// ```
/// use sokkel_ledger::{EntryError, Posting, check_balanced};
/// use sokkel_money::{Currency, Money};
///
/// let (eur, usd) = (Currency::parse("EUR")?, Currency::parse("USD")?);
/// // Converting 10.00 EUR to 11.00 USD: each currency balances on its own.
/// let exchange = [
///     Posting::new("bank:eur", Money::new(-1_000, eur)),
///     Posting::new("exchange", Money::new(1_000, eur)),
///     Posting::new("exchange", Money::new(-1_100, usd)),
///     Posting::new("bank:usd", Money::new(1_100, usd)),
/// ];
/// assert_eq!(check_balanced(&exchange), Ok(()));
/// assert_eq!(check_balanced(&exchange[..3]), Err(EntryError::Unbalanced { currency: usd, sum: -1_100 }));
/// assert_eq!(check_balanced::<&str>(&[]), Err(EntryError::NoPostings));
/// # Ok::<(), sokkel_money::NotACurrency>(())
/// ```
pub fn check_balanced<A>(postings: &[Posting<A>]) -> Result<(), EntryError> {
    if postings.is_empty() {
        return Err(EntryError::NoPostings);
    }
    let mut sums: BTreeMap<Currency, i128> = BTreeMap::new();
    for (i, posting) in postings.iter().enumerate() {
        if posting.amount.is_zero() {
            return Err(EntryError::ZeroPosting { line: i + 1 });
        }
        if posting.amount.minor == i64::MIN {
            return Err(EntryError::OutOfRange { line: i + 1 });
        }
        *sums.entry(posting.amount.currency).or_default() += i128::from(posting.amount.minor);
    }
    match sums.into_iter().find(|(_, sum)| *sum != 0) {
        Some((currency, sum)) => Err(EntryError::Unbalanced { currency, sum }),
        None => Ok(()),
    }
}

/// The id of an entry in storage: a UUID. The `postgres` storage makes
/// version 7, which is ordered by time.
///
/// ```
/// use sokkel_ledger::EntryId;
/// use uuid::Uuid;
///
/// let id = EntryId::new(Uuid::nil());
/// assert_eq!(id.uuid(), Uuid::nil());
/// assert_eq!(id.to_string(), "00000000-0000-0000-0000-000000000000");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryId(Uuid);

impl EntryId {
    /// The entry id `uuid`.
    ///
    /// ```
    /// # use sokkel_ledger::EntryId;
    /// let id = EntryId::new(uuid::Uuid::from_u128(7));
    /// # assert_eq!(id.uuid().as_u128(), 7);
    /// ```
    pub fn new(uuid: Uuid) -> EntryId {
        EntryId(uuid)
    }

    /// The UUID.
    ///
    /// ```
    /// # use sokkel_ledger::EntryId;
    /// assert_eq!(EntryId::new(uuid::Uuid::nil()).uuid(), uuid::Uuid::nil());
    /// ```
    pub fn uuid(self) -> Uuid {
        self.0
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<Uuid> for EntryId {
    fn from(uuid: Uuid) -> Self {
        EntryId(uuid)
    }
}

/// One movement of money: postings that balance in each currency, with
/// what moved it. It can also have an idempotency key, the time it
/// happened, notes, and the entry that it undoes.
///
/// An `Entry` cannot be built out of balance. [`Entry::new`] refuses
/// postings that do not sum to zero in each currency, and nothing changes
/// them afterwards. `A` is the program's account type ([`AccountKey`] for
/// storage) and `K` its kind of entry ([`EntryKind`]).
///
/// [`AccountKey`]: crate::AccountKey
/// [`EntryKind`]: crate::EntryKind
///
/// ```
/// use sokkel_ledger::{Entry, Posting};
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let sale = Entry::new("sale", [
///     Posting::new("buyer", Money::new(-5_000, eur)),
///     Posting::new("revenue", Money::new(5_000, eur)),
/// ])?
/// .with_idempotency_key("order:1001")
/// .with_metadata("order", "1001");
///
/// assert_eq!(*sale.kind(), "sale");
/// assert_eq!(sale.postings().len(), 2);
/// assert_eq!(sale.idempotency_key(), Some("order:1001"));
/// assert_eq!(sale.metadata()["order"], "1001");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry<A, K> {
    kind: K,
    postings: Vec<Posting<A>>,
    idempotency_key: Option<String>,
    time: Option<DateTime<Utc>>,
    metadata: BTreeMap<String, String>,
    reverses: Option<EntryId>,
}

impl<A, K> Entry<A, K> {
    /// An entry of `kind` made of `postings`. It is refused unless they
    /// balance ([`check_balanced`]).
    ///
    /// ```
    /// use sokkel_ledger::{Entry, EntryError, Posting};
    /// use sokkel_money::{Currency, Money};
    ///
    /// let usd = Currency::parse("USD")?;
    /// let fee = |minor| Money::new(minor, usd);
    /// assert!(Entry::new("fee", [Posting::new("cash", fee(-300)), Posting::new("fees", fee(300))]).is_ok());
    /// assert_eq!(
    ///     Entry::new("fee", [Posting::new("cash", fee(-300)), Posting::new("fees", fee(0))]),
    ///     Err(EntryError::ZeroPosting { line: 2 }),
    /// );
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn new(
        kind: K,
        postings: impl IntoIterator<Item = Posting<A>>,
    ) -> Result<Entry<A, K>, EntryError> {
        let postings: Vec<Posting<A>> = postings.into_iter().collect();
        check_balanced(&postings)?;
        Ok(Entry {
            kind,
            postings,
            idempotency_key: None,
            time: None,
            metadata: BTreeMap::new(),
            reverses: None,
        })
    }

    /// The same entry with an idempotency key. Storage records at most one
    /// entry per key, so a retry of the same request adds nothing. A key
    /// is unique across the whole ledger. Start it with what it is for,
    /// such as `order:1001:payment`.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// let entry = Entry::new("sale", [
    ///     Posting::new("buyer", Money::new(-100, eur)),
    ///     Posting::new("revenue", Money::new(100, eur)),
    /// ])?
    /// .with_idempotency_key("checkout:7f3a");
    /// assert_eq!(entry.idempotency_key(), Some("checkout:7f3a"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_idempotency_key(mut self, key: impl Into<String>) -> Entry<A, K> {
        self.idempotency_key = Some(key.into());
        self
    }

    /// The same entry, which happened at `time`. Without a time, storage
    /// uses the time when it records the entry (the database's clock).
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// use chrono::{TimeZone, Utc};
    /// # let eur = Currency::parse("EUR")?;
    /// let new_year = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
    /// let entry = Entry::new("interest", [
    ///     Posting::new("bank", Money::new(1_250, eur)),
    ///     Posting::new("interest", Money::new(-1_250, eur)),
    /// ])?
    /// .with_time(new_year);
    /// assert_eq!(entry.time(), Some(new_year));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_time(mut self, time: DateTime<Utc>) -> Entry<A, K> {
        self.time = Some(time);
        self
    }

    /// The same entry with the note `key` set to `value`, which replaces
    /// any value it had. Notes are the program's own references, such as
    /// an order or an invoice.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// let entry = Entry::new("sale", [
    ///     Posting::new("buyer", Money::new(-100, eur)),
    ///     Posting::new("revenue", Money::new(100, eur)),
    /// ])?
    /// .with_metadata("invoice", "2027-0042")
    /// .with_metadata("channel", "web");
    /// assert_eq!(entry.metadata().len(), 2);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_metadata(
        mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Entry<A, K> {
        self.metadata.insert(key.into(), value.into());
        self
    }

    /// The same entry, marked as undoing all or part of the entry `id`.
    /// [`StoredEntry::reversal`] makes a whole reversal with the mark set.
    /// This method is for a partial one, such as a refund of one item of
    /// an order.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, EntryId, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// # let sale = EntryId::new(uuid::Uuid::nil());
    /// let refund = Entry::new("refund", [
    ///     Posting::new("buyer", Money::new(400, eur)),
    ///     Posting::new("revenue", Money::new(-400, eur)),
    /// ])?
    /// .with_reverses(sale);
    /// assert_eq!(refund.reverses(), Some(sale));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_reverses(mut self, id: EntryId) -> Entry<A, K> {
        self.reverses = Some(id);
        self
    }

    /// What moved the money.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// # let entry = Entry::new("sale", [Posting::new("a", Money::new(1, eur)), Posting::new("b", Money::new(-1, eur))])?;
    /// assert_eq!(*entry.kind(), "sale");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn kind(&self) -> &K {
        &self.kind
    }

    /// Its postings, in the order given. They balance in each currency.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// # let entry = Entry::new("sale", [Posting::new("a", Money::new(1, eur)), Posting::new("b", Money::new(-1, eur))])?;
    /// let sum: i64 = entry.postings().iter().map(|p| p.amount.minor).sum();
    /// assert_eq!(sum, 0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn postings(&self) -> &[Posting<A>] {
        &self.postings
    }

    /// Its idempotency key, if it has one.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// # let entry = Entry::new("sale", [Posting::new("a", Money::new(1, eur)), Posting::new("b", Money::new(-1, eur))])?;
    /// assert_eq!(entry.idempotency_key(), None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn idempotency_key(&self) -> Option<&str> {
        self.idempotency_key.as_deref()
    }

    /// When it happened, if that was given or it was read from storage.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// # let entry = Entry::new("sale", [Posting::new("a", Money::new(1, eur)), Posting::new("b", Money::new(-1, eur))])?;
    /// assert_eq!(entry.time(), None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn time(&self) -> Option<DateTime<Utc>> {
        self.time
    }

    /// Its notes.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// # let entry = Entry::new("sale", [Posting::new("a", Money::new(1, eur)), Posting::new("b", Money::new(-1, eur))])?;
    /// assert!(entry.metadata().is_empty());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn metadata(&self) -> &BTreeMap<String, String> {
        &self.metadata
    }

    /// The entry that it undoes, all or part of it, if any.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// # let entry = Entry::new("sale", [Posting::new("a", Money::new(1, eur)), Posting::new("b", Money::new(-1, eur))])?;
    /// assert_eq!(entry.reverses(), None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn reverses(&self) -> Option<EntryId> {
        self.reverses
    }

    /// The currencies that it moves, each once, ordered by code.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// let eur = Currency::parse("EUR")?;
    /// let entry = Entry::new("sale", [
    ///     Posting::new("a", Money::new(1, eur)),
    ///     Posting::new("b", Money::new(-1, eur)),
    /// ])?;
    /// assert_eq!(entry.currencies(), [eur]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn currencies(&self) -> Vec<Currency> {
        let mut currencies: Vec<Currency> =
            self.postings.iter().map(|p| p.amount.currency).collect();
        currencies.sort_unstable();
        currencies.dedup();
        currencies
    }

    /// An entry of `kind` that undoes this one: every posting negated, in
    /// the same order. It has no key, time or notes of its own. Add them.
    /// For an entry read from storage, [`StoredEntry::reversal`] also
    /// marks which entry it reverses.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, Posting};
    /// # use sokkel_money::{Currency, Money};
    /// let eur = Currency::parse("EUR")?;
    /// let sale = Entry::new("sale", [
    ///     Posting::new("buyer", Money::new(-700, eur)),
    ///     Posting::new("revenue", Money::new(700, eur)),
    /// ])?;
    /// let undo = sale.reversal("correction");
    /// assert_eq!(undo.postings()[0], Posting::new("buyer", Money::new(700, eur)));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn reversal(&self, kind: K) -> Entry<A, K>
    where
        A: Clone,
    {
        // Negating every posting keeps each currency's sum at zero and no
        // amount at nothing, so the reversal balances as this entry does.
        Entry {
            kind,
            postings: self
                .postings
                .iter()
                .cloned()
                .map(Posting::negated)
                .collect(),
            idempotency_key: None,
            time: None,
            metadata: BTreeMap::new(),
            reverses: None,
        }
    }

    /// The same entry with `time` set and its parts given back, for
    /// storage reading an entry it wrote.
    #[cfg(feature = "postgres")]
    pub(crate) fn read_back(
        kind: K,
        postings: Vec<Posting<A>>,
        idempotency_key: Option<String>,
        time: DateTime<Utc>,
        metadata: BTreeMap<String, String>,
        reverses: Option<EntryId>,
    ) -> Result<Entry<A, K>, EntryError> {
        let mut entry = Entry::new(kind, postings)?;
        entry.idempotency_key = idempotency_key;
        entry.time = Some(time);
        entry.metadata = metadata;
        entry.reverses = reverses;
        Ok(entry)
    }
}

/// An entry as storage keeps it: its id, when it was recorded, and the
/// entry with the time when it happened.
///
/// ```
/// use chrono::DateTime;
/// use sokkel_ledger::{Entry, EntryId, Posting, StoredEntry};
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let stored = StoredEntry {
///     id: EntryId::new(uuid::Uuid::nil()),
///     recorded_at: DateTime::UNIX_EPOCH,
///     entry: Entry::new("sale", [
///         Posting::new("buyer", Money::new(-100, eur)),
///         Posting::new("revenue", Money::new(100, eur)),
///     ])?,
/// };
/// assert_eq!(stored.entry.postings().len(), 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredEntry<A, K> {
    /// Its id.
    pub id: EntryId,
    /// When storage wrote it. [`entry.time()`](Entry::time) says when the
    /// money moved.
    pub recorded_at: DateTime<Utc>,
    /// The entry.
    pub entry: Entry<A, K>,
}

impl<A: Clone, K> StoredEntry<A, K> {
    /// An entry of `kind` that undoes this whole entry, marked as
    /// reversing it ([`Entry::reverses`]). Before you record it, add an
    /// idempotency key, so that a retry does not reverse twice.
    ///
    /// ```
    /// # use sokkel_ledger::{Entry, EntryId, Posting, StoredEntry};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// # let stored = StoredEntry {
    /// #     id: EntryId::new(uuid::Uuid::nil()),
    /// #     recorded_at: chrono::DateTime::UNIX_EPOCH,
    /// #     entry: Entry::new("sale", [
    /// #         Posting::new("buyer", Money::new(-100, eur)),
    /// #         Posting::new("revenue", Money::new(100, eur)),
    /// #     ])?,
    /// # };
    /// let undo = stored.reversal("void").with_idempotency_key(format!("void:{}", stored.id));
    /// assert_eq!(undo.reverses(), Some(stored.id));
    /// assert_eq!(undo.postings()[1].amount, Money::new(-100, eur));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn reversal(&self, kind: K) -> Entry<A, K> {
        self.entry.reversal(kind).with_reverses(self.id)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn eur(minor: i64) -> Money {
        Money::new(minor, Currency::parse("EUR").unwrap())
    }

    #[test]
    fn a_sum_past_i64_is_exact() {
        let postings = [
            Posting::new("a", eur(i64::MAX)),
            Posting::new("b", eur(i64::MAX)),
            Posting::new("c", eur(-i64::MAX)),
            Posting::new("d", eur(-i64::MAX)),
        ];
        assert_eq!(
            check_balanced(&postings),
            Ok(()),
            "MAX + MAX - MAX - MAX is zero, though MAX + MAX is past i64"
        );
        assert_eq!(
            check_balanced(&postings[..2]),
            Err(EntryError::Unbalanced {
                currency: eur(0).currency,
                sum: 2 * i128::from(i64::MAX),
            })
        );
        assert_eq!(
            check_balanced(&[Posting::new("a", eur(i64::MIN))]),
            Err(EntryError::OutOfRange { line: 1 })
        );
    }

    #[test]
    fn a_reversal_reverses_only_when_stored() {
        let entry: Entry<&str, &str> =
            Entry::new("x", [Posting::new("a", eur(5)), Posting::new("b", eur(-5))])
                .unwrap()
                .with_idempotency_key("k")
                .with_metadata("m", "v");
        let undo = entry.reversal("y");
        assert_eq!(undo.reverses(), None);
        assert_eq!(undo.idempotency_key(), None);
        assert!(undo.metadata().is_empty());
        assert_eq!(undo.reversal("x").postings(), entry.postings());
    }
}
