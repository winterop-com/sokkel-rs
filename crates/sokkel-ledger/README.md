# sokkel-ledger

Double-entry books for Rust programs. Every movement of money is an entry of
postings that sum to zero in each currency. Thus money only moves between
accounts, and is never made or lost.

The program names its own accounts and kinds of entry. This crate keeps the
rule that entries balance. With its `postgres` feature, it also keeps the
books:

- entries recorded in the program's own transaction, idempotent on a key
- balances now and as of a time
- statements with running balances
- reversals instead of edits

Amounts are [sokkel-money](../sokkel-money) `Money`: integer minor units
with their currency.

- [Quick start](#quick-start)
- [Accounts and kinds](#accounts-and-kinds)
- [Postings and the sign of an amount](#postings-and-the-sign-of-an-amount)
- [Entries balance, or are not made](#entries-balance-or-are-not-made)
- [Reversals, not edits](#reversals-not-edits)
- [Storage in Postgres](#storage-in-postgres)
- [Balances and statements](#balances-and-statements)
- [Testing](#testing)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Not included](#not-included)

The API documentation (`cargo doc -p sokkel-ledger --open`) is the full
guide, with a tested example for every part.

## Quick start

```rust
use sokkel_ledger::{Entry, EntryError, Posting, postgres};
use sokkel_money::{Currency, Money};

let eur = Currency::parse("EUR")?;

// A buyer pays 50.00; the seller earns 42.50 and the platform 7.50.
let sale: Entry<String, String> = Entry::new("sale".into(), [
    Posting::new("payments".into(), Money::new(-5_000, eur)),
    Posting::new("seller:7".into(), Money::new(4_250, eur)),
    Posting::new("commission".into(), Money::new(750, eur)),
])?
.with_idempotency_key("order:1001")
.with_metadata("order", "1001");

// Postings that do not balance make no entry.
let typo = Entry::<String, String>::new("sale".into(), [
    Posting::new("payments".into(), Money::new(-5_000, eur)),
    Posting::new("seller:7".into(), Money::new(4_250, eur)),
]);
assert!(matches!(typo, Err(EntryError::Unbalanced { sum: -750, .. })));

// Once, at start-up: the ledger's tables, with their own migration history.
postgres::MIGRATOR.run(&pool).await?;

// In the transaction that makes the order.
let mut tx = pool.begin().await?;
postgres::record(&mut *tx, &sale).await?;
tx.commit().await?;

assert_eq!(postgres::balance(&pool, &"seller:7".to_owned(), eur).await?, Money::new(4_250, eur));
```

## Accounts and kinds

`Entry<A, K>` is generic over the program's account type and kind type. You can
build entries with any types. Storage keeps them as text through two traits:

| Trait | Methods | Example |
|---|---|---|
| `AccountKey` | `key(&self) -> Cow<str>`, `from_key(&str) -> Option<Self>` | `seller:42`, `payments` |
| `EntryKind` | `name(&self) -> &str`, `from_name(&str) -> Option<Self>` | `sale`, `refund` |

`String` implements both, for accounts that are data and not code. An account
has a separate balance for each currency. You can sum related accounts with a
common key prefix (`seller:`) as a group.

## Postings and the sign of an amount

A `Posting` is an account and an amount. A positive amount moved into the
account, and a negative amount moved out of it. The balance is the sum. There
are no separate debit and credit columns. The meaning of the account in the
program tells if a positive balance is money held or money owed.

## Entries balance, or are not made

`Entry::new(kind, postings)` checks the postings (`check_balanced`) and
refuses, as an `EntryError`:

| Refusal | When |
|---|---|
| `NoPostings` | there are none |
| `ZeroPosting { line }` | a posting moves nothing |
| `OutOfRange { line }` | a posting is `i64::MIN`, which has no negation to reverse it |
| `Unbalanced { currency, sum }` | the postings in a currency do not sum to zero (summed exactly, in `i128`) |

Nothing changes the postings of an entry afterwards, so an unbalanced entry
cannot get into the books. An entry may have more than one currency (an
exchange), and each currency balances on its own. Builders add an idempotency
key, the time it happened, notes (string pairs), and the entry that it
reverses.

## Reversals, not edits

Entries are never changed or deleted.

- `Entry::reversal(kind)` negates every posting.
- `StoredEntry::reversal(kind)` also marks the entry that it reverses.
- `postgres::reverse(conn, id, kind, key)` loads, reverses and records in one
  call, idempotent on the key.

A partial correction (a refund of one item) is an entry of that part, marked
with `with_reverses(id)`.

## Storage in Postgres

`postgres::MIGRATOR` makes two tables, `sokkel_ledger_entries` and
`sokkel_ledger_postings`. It records what it ran in its own history table,
`_sokkel_ledger_migrations`, so its versions never collide with the program's
migrations.

- **`record(conn, &entry)`** writes the entry and its postings in one
  statement. Given `&mut *tx`, it commits or rolls back with the caller's
  transaction.
- **Idempotent on the key.** If the key of an entry is already in the books,
  `record` adds nothing and returns `Recorded::Duplicate(id)`. A different
  entry under the same key is a bug, and is refused as `Error::KeyReused`.
  Concurrent writers of one key are safe: the second waits for the first.
- **The database keeps the rules too.**
  - At commit, a deferred trigger refuses an entry without postings, or an
    entry whose postings do not balance per currency. It does this however the
    entry was written.
  - You cannot add postings to an entry that another transaction wrote.
  - You cannot give a posting a different time from its entry.
  - You cannot update or delete rows.
- **Time.** An entry happened at its `with_time`, or at the database's
  `now()`. `recorded_at` says when it was written.

## Balances and statements

| Function | Returns |
|---|---|
| `balance(ex, &account, currency)` | The sum of the account's postings |
| `balance_as_of(ex, &account, currency, time)` | The same, of entries that happened at or before `time` |
| `balances(ex, prefix)` | Every non-zero balance of the accounts under a key prefix, per currency |
| `statement(ex, &account, currency, start..end)` | Opening balance, each posting with the balance after it, closing balance |
| `entry(ex, id)` | A stored entry with its postings, key, notes and times |

The span of a statement is half open, so monthly statements do not miss or
repeat a posting. A statement is read in one query, so it is consistent.

## Testing

With `#[sqlx::test]`, pass `migrator = "sokkel_ledger::postgres::MIGRATOR"`. If
a test uses the program's own migrator, run `MIGRATOR.run(&pool)` first.

The tests of the crate run against a real Postgres, with a fresh database for
each: `DATABASE_URL=postgres://... cargo test -p sokkel-ledger`. The balance
rule is also tested over thousands of random entries (`tests/balance.rs`).

## Examples

| Example | Shows |
|---|---|
| `entries` | Accounts as an enum, a sale with VAT, a refused slip, an exchange, a reversal. It uses no database |
| `marketplace` | A buyer pays, the platform takes its commission, an item is refunded, and the seller is paid out. It shows balances and a statement. It needs `DATABASE_URL`, works in a schema of its own, and drops that schema |

```sh
cargo run -p sokkel-ledger --example entries
DATABASE_URL=postgres://localhost/scratch cargo run -p sokkel-ledger --example marketplace
```

## Features and dependencies

- `postgres` (default): the storage, on sqlx with Tokio. For the types and the
  balance rule alone, with no I/O, turn default features off.

Dependencies: `sokkel-money`, `chrono`, `uuid`; with `postgres`, `sqlx`.

## Not included

Possible later work:

- a normal (debit or credit) side per account
- limits, such as a balance that may not go below zero
- a way to close periods
- exchange rates
- storage other than Postgres
