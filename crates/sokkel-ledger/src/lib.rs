//! Double-entry books. Every movement of money is an entry of postings
//! that sum to zero, in each currency. Thus money is never made or lost
//! between accounts. It only moves.
//!
//! The program names its accounts and its kinds of entry, with its own
//! types. This crate makes sure that entries balance. With the `postgres`
//! feature, it also keeps the books:
//!
//! - entries recorded in the program's own transaction, idempotent on a
//!   key
//! - balances now and at a time
//! - statements with running balances
//! - reversals instead of edits
//!
//! Amounts are [`sokkel_money::Money`]: integer minor units with their
//! currency.
//!
//! Contents:
//!
//! - [Quick start](#quick-start)
//! - [Accounts and kinds](#accounts-and-kinds)
//! - [Postings and the sign of an amount](#postings-and-the-sign-of-an-amount)
//! - [Entries balance, or are not made](#entries-balance-or-are-not-made)
//! - [Correcting the books: reversals](#correcting-the-books-reversals)
//! - [Storage in Postgres](#storage-in-postgres)
//! - [Balances and statements](#balances-and-statements)
//! - [Features](#features)
//! - [Not included](#not-included)
//!
//! Runnable programs are in the crate's `examples/` directory:
//! `cargo run --example entries` (no database) and
//! `cargo run --example marketplace` (with `DATABASE_URL`).
//!
//! # Quick start
//!
//! ```
//! use sokkel_ledger::{Entry, EntryError, Posting};
//! use sokkel_money::{Currency, Money};
//!
//! let eur = Currency::parse("EUR")?;
//! let eur = |minor| Money::new(minor, eur);
//!
//! // A buyer pays 50.00: the payment processor holds it, and the shop
//! // earns it. In from one account, out of another, summing to zero.
//! let sale = Entry::new("sale", [
//!     Posting::new("processor", eur(5_000)),
//!     Posting::new("buyer", eur(-5_000)),
//! ])?;
//! assert_eq!(sale.postings().len(), 2);
//!
//! // Postings that do not balance make no entry.
//! let typo = Entry::new("sale", [
//!     Posting::new("processor", eur(5_000)),
//!     Posting::new("buyer", eur(-500)),
//! ]);
//! assert!(matches!(typo, Err(EntryError::Unbalanced { sum: 4_500, .. })));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Accounts and kinds
//!
//! An entry is generic over the program's account type `A` and kind type
//! `K`. You can build entries with any type. Storage needs the types as
//! text, through two traits: [`AccountKey`] (`key` and `from_key`, such as
//! `seller:42`) and [`EntryKind`] (`name` and `from_name`, such as
//! `refund`). `String` implements both, for programs whose accounts are
//! data and not code.
//!
//! An account holds a separate balance in each currency that it has
//! postings in. An account and a currency together have a balance. If you
//! give related accounts a common prefix (`seller:1`, `seller:2`), storage
//! can sum them as a group.
//!
//! ```
//! use std::borrow::Cow;
//! use sokkel_ledger::{AccountKey, EntryKind};
//!
//! #[derive(Clone, Copy, Debug, PartialEq, Eq)]
//! enum Account {
//!     Processor,
//!     Commission,
//!     Seller(u32),
//! }
//!
//! impl AccountKey for Account {
//!     fn key(&self) -> Cow<'_, str> {
//!         match self {
//!             Account::Processor => "processor".into(),
//!             Account::Commission => "commission".into(),
//!             Account::Seller(id) => format!("seller:{id}").into(),
//!         }
//!     }
//!     fn from_key(key: &str) -> Option<Self> {
//!         match key {
//!             "processor" => Some(Account::Processor),
//!             "commission" => Some(Account::Commission),
//!             _ => key.strip_prefix("seller:")?.parse().ok().map(Account::Seller),
//!         }
//!     }
//! }
//!
//! #[derive(Clone, Copy, Debug, PartialEq, Eq)]
//! enum Kind {
//!     Sale,
//!     Payout,
//! }
//!
//! impl EntryKind for Kind {
//!     fn name(&self) -> &str {
//!         match self {
//!             Kind::Sale => "sale",
//!             Kind::Payout => "payout",
//!         }
//!     }
//!     fn from_name(name: &str) -> Option<Self> {
//!         [Kind::Sale, Kind::Payout].into_iter().find(|k| k.name() == name)
//!     }
//! }
//!
//! assert_eq!(Account::from_key("seller:9"), Some(Account::Seller(9)));
//! assert_eq!(Kind::from_name("payout"), Some(Kind::Payout));
//! ```
//!
//! # Postings and the sign of an amount
//!
//! A [`Posting`] is an account and an amount. A positive amount moved into
//! the account, a negative one out of it. The balance of an account is the
//! sum of its postings.
//!
//! Debit and credit are not separate columns. A positive balance can be
//! money that the account holds (cash, a processor's float). It can also
//! be money that the account is owed or owes (a seller's earnings). The
//! meaning belongs to the account. The program knows it, and shows it as
//! it likes.
//!
//! # Entries balance, or are not made
//!
//! An [`Entry`] is postings with what moved the money. It can also have an
//! idempotency key, the time it happened and notes (string pairs, such as
//! an order number).
//!
//! [`Entry::new`] refuses postings that do not make a balanced entry
//! ([`check_balanced`]):
//!
//! - no postings
//! - a posting of zero
//! - a posting of `i64::MIN`
//! - postings that do not sum to zero in some currency (the sum is exact,
//!   wider than `i64`)
//!
//! There is no other way to build an entry, and nothing changes its
//! postings afterwards. Thus the books cannot be written out of balance.
//!
//! An entry can move several currencies, and each balances on its own. An
//! exchange takes euros out of one account and puts dollars into another,
//! with the exchange's account between them.
//!
//! ```
//! use sokkel_ledger::{Entry, EntryError, Posting};
//! use sokkel_money::{Currency, Money};
//!
//! let (eur, usd) = (Currency::parse("EUR")?, Currency::parse("USD")?);
//! let exchange = Entry::new("exchange", [
//!     Posting::new("bank:eur", Money::new(-10_000, eur)),
//!     Posting::new("fx", Money::new(10_000, eur)),
//!     Posting::new("fx", Money::new(-10_850, usd)),
//!     Posting::new("bank:usd", Money::new(10_850, usd)),
//! ])?;
//! assert_eq!(exchange.currencies(), [eur, usd]);
//!
//! // Balanced in sum, but not in each currency: refused.
//! let mixed = Entry::new("exchange", [
//!     Posting::new("bank:eur", Money::new(-100, eur)),
//!     Posting::new("bank:usd", Money::new(100, usd)),
//! ]);
//! assert_eq!(mixed, Err(EntryError::Unbalanced { currency: eur, sum: -100 }));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Correcting the books: reversals
//!
//! Entries are never edited or deleted. A new entry undoes a mistake.
//! [`Entry::reversal`] negates every posting. [`StoredEntry::reversal`]
//! also marks the entry that it reverses ([`Entry::reverses`]).
//!
//! To undo a part of an entry, such as a refund of one item of an order,
//! make an entry of that part. Mark it with [`Entry::with_reverses`]. In
//! both cases the history stays: what happened, and what corrected it.
//!
//! ```
//! use sokkel_ledger::{Entry, Posting};
//! use sokkel_money::{Currency, Money};
//!
//! let eur = Currency::parse("EUR")?;
//! let charge = Entry::new("charge", [
//!     Posting::new("buyer", Money::new(-1_500, eur)),
//!     Posting::new("revenue", Money::new(1_500, eur)),
//! ])?;
//! let undo = charge.reversal("refund");
//! // The two together leave every account as it was.
//! for account in ["buyer", "revenue"] {
//!     let net: i64 = charge.postings().iter().chain(undo.postings())
//!         .filter(|p| p.account == account)
//!         .map(|p| p.amount.minor)
//!         .sum();
//!     assert_eq!(net, 0);
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Storage in Postgres
//!
//! With the `postgres` feature (on by default), the [`postgres`] module
//! keeps the books in two tables. Its [`MIGRATOR`](postgres::MIGRATOR)
//! makes them. It records what it ran in its own history table,
//! `_sokkel_ledger_migrations`, so it never collides with the program's
//! migrations.
//!
//! [`postgres::record`] writes an entry in one statement. If you give it a
//! transaction, the entry commits exactly with the change that needs it.
//! An entry with an idempotency key is recorded once. If you record it
//! again, nothing is added and you get the entry that is already there. A
//! different entry under the same key is refused.
//!
//! The database checks the rules again:
//!
//! - An entry that does not balance is refused at commit.
//! - Postings are never added to an entry that is already written.
//! - Rows are never updated or deleted.
//!
//! ```
//! # #[cfg(not(feature = "postgres"))] fn main() {}
//! # #[cfg(feature = "postgres")]
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
//! # sokkel_ledger::doc_support::with_database(|pool| async move {
//! use sokkel_ledger::{Entry, Posting, postgres};
//! use sokkel_money::{Currency, Money};
//!
//! // Once, at start-up, beside the program's own migrations.
//! postgres::MIGRATOR.run(&pool).await?;
//!
//! let nok = Currency::parse("NOK")?;
//! let sale: Entry<String, String> = Entry::new("sale".to_owned(), [
//!     Posting::new("processor".to_owned(), Money::new(29_900, nok)),
//!     Posting::new("seller:1".to_owned(), Money::new(-29_900, nok)),
//! ])?
//! .with_idempotency_key("order:2001")
//! .with_metadata("order", "2001");
//!
//! let mut tx = pool.begin().await?;
//! // ... the order's own changes, in `tx` ...
//! let recorded = postgres::record(&mut *tx, &sale).await?;
//! tx.commit().await?;
//!
//! assert!(postgres::record(&pool, &sale).await?.is_duplicate());
//! let stored = postgres::entry::<String, String>(&pool, recorded.id()).await?.expect("recorded");
//! assert_eq!(stored.entry.metadata()["order"], "2001");
//! # Ok(()) }).await }
//! ```
//!
//! # Balances and statements
//!
//! - [`postgres::balance`] sums an account in a currency.
//! - [`postgres::balance_as_of`] gives the balance at a time. It uses when
//!   entries happened, not when they were written. Thus an entry dated in
//!   the past counts there.
//! - [`postgres::balances`] sums every account under a key prefix in one
//!   query, such as everything owed to sellers.
//! - [`postgres::statement`] lists the postings of an account over a span
//!   of time. It has the balance before the span, after each line and at
//!   the end.
//!
//! ```
//! # #[cfg(not(feature = "postgres"))] fn main() {}
//! # #[cfg(feature = "postgres")]
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
//! # sokkel_ledger::doc_support::with_database(|pool| async move {
//! use chrono::{TimeZone, Utc};
//! use sokkel_ledger::{Entry, Posting, postgres};
//! use sokkel_money::{Currency, Money};
//!
//! let eur = Currency::parse("EUR")?;
//! let day = |d| Utc.with_ymd_and_hms(2027, 6, d, 10, 0, 0).unwrap();
//! let seller = "seller:3".to_owned();
//! for (d, kind, minor) in [(1, "sale", 4_000), (2, "sale", 2_500), (5, "payout", -6_500)] {
//!     let entry: Entry<String, String> = Entry::new(kind.to_owned(), [
//!         Posting::new(seller.clone(), Money::new(minor, eur)),
//!         Posting::new("processor".to_owned(), Money::new(-minor, eur)),
//!     ])?
//!     .with_time(day(d));
//!     postgres::record(&pool, &entry).await?;
//! }
//!
//! assert_eq!(postgres::balance(&pool, &seller, eur).await?, Money::new(0, eur));
//! assert_eq!(postgres::balance_as_of(&pool, &seller, eur, day(3)).await?, Money::new(6_500, eur));
//!
//! let june = postgres::statement::<String, String>(&pool, &seller, eur, day(1)..day(30)).await?;
//! let running: Vec<i64> = june.lines.iter().map(|l| l.balance.minor).collect();
//! assert_eq!(running, [4_000, 6_500, 0]);
//! # Ok(()) }).await }
//! ```
//!
//! # Features
//!
//! - `postgres` (default): the [`postgres`] module, on sqlx with Tokio.
//!   Without it, the crate has no I/O: only the types and the balance
//!   rule. That is for a program that keeps its books elsewhere. It is
//!   also for a domain crate that builds entries for storage that it does
//!   not know.
//!
//! The dependencies are `sokkel-money`, `chrono` (when entries happened)
//! and `uuid` (entry ids). With `postgres`, there is also `sqlx`.
//!
//! # Not included
//!
//! These are possible later work:
//!
//! - a normal (debit or credit) side per account, to show balances with
//!   the sign that people expect
//! - limits, such as an account that may not go below zero
//! - a way to close periods
//! - exchange rates (an exchange is an entry that the program prices)
//! - storage other than Postgres

#![warn(missing_docs, clippy::pedantic)]
// The guide links to the storage, which is not there without its feature.
#![cfg_attr(not(feature = "postgres"), allow(rustdoc::broken_intra_doc_links))]
#![allow(
    clippy::module_name_repetitions,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::doc_markdown
)]

mod account;
#[cfg(feature = "postgres")]
#[doc(hidden)]
pub mod doc_support;
mod entry;
#[cfg(feature = "postgres")]
pub mod postgres;
mod statement;

pub use account::{AccountKey, EntryKind};
pub use entry::{Entry, EntryError, EntryId, Posting, StoredEntry, check_balanced};
pub use statement::{Balance, Statement, StatementLine};
