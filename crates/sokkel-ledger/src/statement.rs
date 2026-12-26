//! Balances and statements: what storage reads back.

use std::collections::BTreeMap;
use std::ops::Range;

use chrono::{DateTime, Utc};
use sokkel_money::Money;

use crate::EntryId;

/// What an account holds in one currency: the sum of its postings.
///
/// ```
/// use sokkel_ledger::Balance;
/// use sokkel_money::{Currency, Money};
///
/// let balance = Balance { account: "seller:42".to_owned(), amount: Money::new(8_500, Currency::parse("EUR")?) };
/// assert!(balance.amount.is_positive());
/// # Ok::<(), sokkel_money::NotACurrency>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Balance<A> {
    /// The account.
    pub account: A,
    /// The sum of its postings in the amount's currency.
    pub amount: Money,
}

/// One posting on an account's statement, with the balance after it.
///
/// ```
/// use chrono::DateTime;
/// use sokkel_ledger::{EntryId, StatementLine};
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let line = StatementLine {
///     entry: EntryId::new(uuid::Uuid::nil()),
///     kind: "sale".to_owned(),
///     time: DateTime::UNIX_EPOCH,
///     amount: Money::new(8_500, eur),
///     balance: Money::new(8_500, eur),
///     metadata: Default::default(),
/// };
/// assert_eq!(line.amount, line.balance);
/// # Ok::<(), sokkel_money::NotACurrency>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementLine<K> {
    /// The entry that the posting is part of.
    pub entry: EntryId,
    /// What moved the money.
    pub kind: K,
    /// When it moved.
    pub time: DateTime<Utc>,
    /// What moved into the account. A negative amount moved out of it. An
    /// entry with several postings on the account has a line for each.
    pub amount: Money,
    /// The account's balance after this line.
    pub balance: Money,
    /// The entry's notes.
    pub metadata: BTreeMap<String, String>,
}

/// An account's postings in one currency over a span of time, with the
/// balance before, after each, and at the end.
///
/// The span is half open: from its start, up to and not including its end.
/// Thus consecutive statements (one per month) do not miss or repeat a
/// posting. Lines are in the order in which the money moved. Postings at
/// the same time are ordered by entry id, then by their place in the
/// entry.
///
/// ```
/// use chrono::{TimeZone, Utc};
/// use sokkel_ledger::Statement;
/// use sokkel_money::{Currency, Money};
///
/// let eur = Currency::parse("EUR")?;
/// let january = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap()..Utc.with_ymd_and_hms(2027, 2, 1, 0, 0, 0).unwrap();
/// let quiet = Statement {
///     account: "seller:42".to_owned(),
///     span: january,
///     opening: Money::new(1_000, eur),
///     lines: Vec::<sokkel_ledger::StatementLine<String>>::new(),
///     closing: Money::new(1_000, eur),
/// };
/// assert_eq!(quiet.change(), Some(Money::new(0, eur)));
/// # Ok::<(), sokkel_money::NotACurrency>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement<A, K> {
    /// The account.
    pub account: A,
    /// The span of time it covers: from `start`, up to `end`.
    pub span: Range<DateTime<Utc>>,
    /// The balance before the span: every posting before its start.
    pub opening: Money,
    /// The postings in the span, each with the balance after it.
    pub lines: Vec<StatementLine<K>>,
    /// The balance at the end of the span: the opening balance plus every
    /// line.
    pub closing: Money,
}

impl<A, K> Statement<A, K> {
    /// How much the balance changed over the span: closing less opening.
    /// `None` if that is past what `i64` holds.
    ///
    /// ```
    /// # use sokkel_ledger::{Statement, StatementLine};
    /// # use sokkel_money::{Currency, Money};
    /// # let eur = Currency::parse("EUR")?;
    /// # let now = chrono::DateTime::UNIX_EPOCH;
    /// let s = Statement::<&str, &str> {
    ///     account: "cash",
    ///     span: now..now,
    ///     opening: Money::new(500, eur),
    ///     lines: Vec::new(),
    ///     closing: Money::new(1_250, eur),
    /// };
    /// assert_eq!(s.change(), Some(Money::new(750, eur)));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn change(&self) -> Option<Money> {
        let minor = self.closing.minor.checked_sub(self.opening.minor)?;
        Some(Money::new(minor, self.closing.currency))
    }
}
