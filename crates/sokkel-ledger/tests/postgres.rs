//! The books in a real Postgres, a fresh database per test: recording in
//! the caller's transaction, idempotency, the database's own checks,
//! balances, statements and reversals.

#![cfg(feature = "postgres")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::borrow::Cow;

use chrono::{DateTime, TimeZone, Utc};
use sokkel_ledger::postgres::{self, Error, Recorded};
use sokkel_ledger::{AccountKey, Entry, EntryKind, Posting};
use sokkel_money::{Currency, Money};
use sqlx::PgPool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Account {
    Processor,
    Commission,
    Seller(u32),
    Payouts,
}

impl AccountKey for Account {
    fn key(&self) -> Cow<'_, str> {
        match self {
            Account::Processor => "processor".into(),
            Account::Commission => "commission".into(),
            Account::Seller(id) => format!("seller:{id}").into(),
            Account::Payouts => "payouts".into(),
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "processor" => Some(Account::Processor),
            "commission" => Some(Account::Commission),
            "payouts" => Some(Account::Payouts),
            _ => key
                .strip_prefix("seller:")?
                .parse()
                .ok()
                .map(Account::Seller),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Sale,
    Refund,
    Payout,
}

impl EntryKind for Kind {
    fn name(&self) -> &str {
        match self {
            Kind::Sale => "sale",
            Kind::Refund => "refund",
            Kind::Payout => "payout",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Kind::Sale, Kind::Refund, Kind::Payout]
            .into_iter()
            .find(|k| k.name() == name)
    }
}

fn eur(minor: i64) -> Money {
    Money::new(minor, Currency::parse("EUR").unwrap())
}

fn day(d: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 4, d, 12, 0, 0).unwrap()
}

/// A sale of `minor` by seller 1, with 10 % commission.
fn sale(minor: i64) -> Entry<Account, Kind> {
    let commission = minor / 10;
    Entry::new(
        Kind::Sale,
        [
            Posting::new(Account::Processor, eur(minor)),
            Posting::new(Account::Seller(1), eur(-(minor - commission))),
            Posting::new(Account::Commission, eur(-commission)),
        ],
    )
    .unwrap()
}

async fn balance(pool: &PgPool, account: Account) -> i64 {
    postgres::balance(pool, &account, eur(0).currency)
        .await
        .unwrap()
        .minor
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn an_entry_is_recorded_and_read_back(pool: PgPool) {
    let entry = sale(10_000)
        .with_idempotency_key("order:1")
        .with_metadata("order", "1")
        .with_time(day(2));
    let id = postgres::record(&pool, &entry).await.unwrap();
    assert!(matches!(id, Recorded::New(_)));

    let stored = postgres::entry::<Account, Kind>(&pool, id.id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.id, id.id());
    assert_eq!(
        stored.entry, entry,
        "kind, postings in order, key, notes and time"
    );
    assert_eq!(balance(&pool, Account::Seller(1)).await, -9_000);
    assert_eq!(balance(&pool, Account::Commission).await, -1_000);
    assert_eq!(balance(&pool, Account::Processor).await, 10_000);
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn an_entry_commits_and_rolls_back_with_the_callers_transaction(pool: PgPool) {
    let mut tx = pool.begin().await.unwrap();
    postgres::record(&mut *tx, &sale(5_000)).await.unwrap();
    assert_eq!(
        postgres::balance(&mut *tx, &Account::Processor, eur(0).currency)
            .await
            .unwrap(),
        eur(5_000),
        "seen inside"
    );
    assert_eq!(balance(&pool, Account::Processor).await, 0, "not outside");
    tx.rollback().await.unwrap();
    assert_eq!(balance(&pool, Account::Processor).await, 0);

    let mut tx = pool.begin().await.unwrap();
    postgres::record(&mut *tx, &sale(5_000)).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(balance(&pool, Account::Processor).await, 5_000);
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn an_idempotency_key_records_once(pool: PgPool) {
    let entry = sale(2_000).with_idempotency_key("order:7");
    let first = postgres::record(&pool, &entry).await.unwrap();
    for _ in 0..3 {
        assert_eq!(
            postgres::record(&pool, &entry).await.unwrap(),
            Recorded::Duplicate(first.id())
        );
    }
    assert_eq!(balance(&pool, Account::Processor).await, 2_000);

    // The same key with anything different is a bug, and refused.
    for other in [
        sale(2_001).with_idempotency_key("order:7"),
        sale(2_000)
            .with_idempotency_key("order:7")
            .with_metadata("x", "y"),
        sale(2_000)
            .with_idempotency_key("order:7")
            .with_time(day(1)),
        entry.reversal(Kind::Refund).with_idempotency_key("order:7"),
    ] {
        match postgres::record(&pool, &other).await {
            Err(Error::KeyReused { key, existing }) => {
                assert_eq!((key.as_str(), existing), ("order:7", first.id()));
            }
            other => panic!("not refused: {other:?}"),
        }
    }
    // A time finer than Postgres keeps is compared as it is kept.
    let fine = day(3) + chrono::Duration::nanoseconds(1_234_567);
    let timed = sale(2_000).with_idempotency_key("order:8").with_time(fine);
    let first = postgres::record(&pool, &timed).await.unwrap();
    assert_eq!(
        postgres::record(&pool, &timed).await.unwrap(),
        Recorded::Duplicate(first.id())
    );
    let stored = postgres::entry::<Account, Kind>(&pool, first.id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.entry.time(),
        Some(day(3) + chrono::Duration::microseconds(1_234))
    );

    // Entries without a key are each their own.
    postgres::record(&pool, &sale(10)).await.unwrap();
    postgres::record(&pool, &sale(10)).await.unwrap();
    assert_eq!(balance(&pool, Account::Processor).await, 4_020);
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn the_same_key_from_two_transactions_at_once_records_once(pool: PgPool) {
    let entry = sale(3_000).with_idempotency_key("order:9");
    let mut first = pool.begin().await.unwrap();
    let a = postgres::record(&mut *first, &entry).await.unwrap();
    let pool2 = pool.clone();
    let entry2 = entry.clone();
    // The second waits on the first's row until it commits.
    let second = tokio::spawn(async move { postgres::record(&pool2, &entry2).await.unwrap() });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!second.is_finished(), "the second waits for the first");
    first.commit().await.unwrap();
    assert_eq!(second.await.unwrap(), Recorded::Duplicate(a.id()));
    assert_eq!(balance(&pool, Account::Processor).await, 3_000);
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn the_database_refuses_unbalanced_entries_and_edits(pool: PgPool) {
    let id = postgres::record(&pool, &sale(1_000)).await.unwrap().id();

    // Written around the API: refused when the transaction commits.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO sokkel_ledger_entries (id, kind, at) VALUES (gen_random_uuid(), 'x', now())",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let error = tx.commit().await.unwrap_err().to_string();
    assert!(error.contains("has no postings"), "{error}");

    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "WITH e AS (INSERT INTO sokkel_ledger_entries (id, kind, at)
                    VALUES (gen_random_uuid(), 'x', now()) RETURNING id, at)
         INSERT INTO sokkel_ledger_postings (entry_id, line, account, currency, amount, at)
         SELECT id, 1, 'a', 'EUR', 5, at FROM e",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let error = tx.commit().await.unwrap_err().to_string();
    assert!(error.contains("does not balance"), "{error}");

    // Postings dated apart from their entry: refused.
    let error = sqlx::query(
        "WITH e AS (INSERT INTO sokkel_ledger_entries (id, kind, at)
                    VALUES (gen_random_uuid(), 'x', now()) RETURNING id, at)
         INSERT INTO sokkel_ledger_postings (entry_id, line, account, currency, amount, at)
         SELECT id, 1, 'a', 'EUR', 5, at FROM e
         UNION ALL SELECT id, 2, 'b', 'EUR', -5, at + interval '1 month' FROM e",
    )
    .execute(&pool)
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("not at the entry's time"), "{error}");

    // Balanced postings added to an entry already in the books: refused.
    let error = sqlx::query(
        "INSERT INTO sokkel_ledger_postings (entry_id, line, account, currency, amount, at)
         SELECT id, l, a, 'EUR', m, at FROM sokkel_ledger_entries,
             (VALUES (10, 'a', 7), (11, 'b', -7)) AS t (l, a, m)
         WHERE id = $1",
    )
    .bind(id.uuid())
    .execute(&pool)
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("already written"), "{error}");

    for statement in [
        "UPDATE sokkel_ledger_postings SET amount = amount * 2 WHERE entry_id = $1",
        "DELETE FROM sokkel_ledger_postings WHERE entry_id = $1",
        "UPDATE sokkel_ledger_entries SET kind = 'other' WHERE id = $1",
        "DELETE FROM sokkel_ledger_entries WHERE id = $1",
    ] {
        let error = sqlx::query(statement)
            .bind(id.uuid())
            .execute(&pool)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("append-only"), "{statement}: {error}");
    }
    assert_eq!(balance(&pool, Account::Processor).await, 1_000);
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn balances_as_of_a_time_and_by_prefix(pool: PgPool) {
    postgres::record(&pool, &sale(10_000).with_time(day(1)))
        .await
        .unwrap();
    let other_seller = Entry::new(
        Kind::Sale,
        [
            Posting::new(Account::Processor, eur(500)),
            Posting::new(Account::Seller(22), eur(-500)),
        ],
    )
    .unwrap()
    .with_time(day(3));
    postgres::record(&pool, &other_seller).await.unwrap();
    let paid = Entry::new(
        Kind::Payout,
        [
            Posting::new(Account::Seller(1), eur(9_000)),
            Posting::new(Account::Payouts, eur(-9_000)),
        ],
    )
    .unwrap()
    .with_time(day(5));
    postgres::record(&pool, &paid).await.unwrap();

    let at = |d| postgres::balance_as_of(&pool, &Account::Seller(1), eur(0).currency, day(d));
    assert_eq!(
        at(1).await.unwrap(),
        eur(-9_000),
        "the moment itself counts"
    );
    assert_eq!(at(4).await.unwrap(), eur(-9_000));
    assert_eq!(at(5).await.unwrap(), eur(0));

    let sellers = postgres::balances::<Account>(&pool, "seller:")
        .await
        .unwrap();
    let sellers: Vec<(Account, i64)> = sellers
        .iter()
        .map(|b| (b.account, b.amount.minor))
        .collect();
    assert_eq!(
        sellers,
        [(Account::Seller(22), -500)],
        "zero balances are left out"
    );

    // Over every account, each currency sums to zero.
    let all = postgres::balances::<Account>(&pool, "").await.unwrap();
    assert_eq!(all.iter().map(|b| b.amount.minor).sum::<i64>(), 0);
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn a_statement_has_running_balances_over_a_half_open_span(pool: PgPool) {
    for (d, minor) in [(1, 1_000), (2, 2_000), (2, 3_000), (6, 4_000)] {
        postgres::record(&pool, &sale(minor).with_time(day(d)))
            .await
            .unwrap();
    }
    let s = postgres::statement::<Account, Kind>(
        &pool,
        &Account::Processor,
        eur(0).currency,
        day(2)..day(6),
    )
    .await
    .unwrap();
    assert_eq!(s.opening, eur(1_000));
    let lines: Vec<(i64, i64)> = s
        .lines
        .iter()
        .map(|l| (l.amount.minor, l.balance.minor))
        .collect();
    let mut expected = [(2_000, 3_000), (3_000, 6_000)];
    if s.lines[0].entry > s.lines[1].entry {
        expected = [(3_000, 4_000), (2_000, 6_000)];
    }
    assert_eq!(lines, expected, "same time: by entry id");
    assert!(s.lines.iter().all(|l| l.kind == Kind::Sale));
    assert_eq!(s.closing, eur(6_000));
    assert_eq!(s.change(), Some(eur(5_000)));

    // A span with nothing in it still has its opening balance.
    let quiet = postgres::statement::<Account, Kind>(
        &pool,
        &Account::Processor,
        eur(0).currency,
        day(3)..day(5),
    )
    .await
    .unwrap();
    assert!(quiet.lines.is_empty());
    assert_eq!((quiet.opening, quiet.closing), (eur(6_000), eur(6_000)));
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn a_reversal_undoes_an_entry_once_per_key(pool: PgPool) {
    let id = postgres::record(&pool, &sale(8_000)).await.unwrap().id();
    let key = format!("refund:{id}");
    let undone = postgres::reverse::<Account, Kind>(&pool, id, Kind::Refund, &key)
        .await
        .unwrap();
    assert!(!undone.is_duplicate());
    assert!(
        postgres::reverse::<Account, Kind>(&pool, id, Kind::Refund, &key)
            .await
            .unwrap()
            .is_duplicate()
    );
    for account in [Account::Processor, Account::Seller(1), Account::Commission] {
        assert_eq!(balance(&pool, account).await, 0, "{account:?}");
    }
    let stored = postgres::entry::<Account, Kind>(&pool, undone.id())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.entry.reverses(), Some(id));
    assert_eq!(*stored.entry.kind(), Kind::Refund);

    let nowhere = sokkel_ledger::EntryId::new(uuid_nil());
    assert!(matches!(
        postgres::reverse::<Account, Kind>(&pool, nowhere, Kind::Refund, "x").await,
        Err(Error::NotFound(_))
    ));
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn keys_the_program_does_not_read_are_reported(pool: PgPool) {
    let strange = Entry::new(
        "sale".to_owned(),
        [
            Posting::new("seller:abc".to_owned(), eur(1)),
            Posting::new("processor".to_owned(), eur(-1)),
        ],
    )
    .unwrap();
    let id = postgres::record(&pool, &strange).await.unwrap().id();
    match postgres::entry::<Account, Kind>(&pool, id).await {
        Err(Error::Unreadable { what, value }) => {
            assert_eq!((what, value.as_str()), ("account", "seller:abc"));
        }
        other => panic!("{other:?}"),
    }
    assert!(
        postgres::balances::<Account>(&pool, "seller:")
            .await
            .is_err()
    );
}

fn uuid_nil() -> sqlx::types::Uuid {
    sqlx::types::Uuid::nil()
}

#[sqlx::test(migrator = "sokkel_ledger::postgres::MIGRATOR")]
async fn a_balance_past_i64_is_an_error_not_a_wrong_number(pool: PgPool) {
    for (d, minor) in [(1, i64::MAX), (2, 1), (3, -1)] {
        let entry = Entry::new(
            Kind::Sale,
            [
                Posting::new(Account::Processor, eur(minor)),
                Posting::new(Account::Seller(1), eur(-minor)),
            ],
        )
        .unwrap()
        .with_time(day(d));
        postgres::record(&pool, &entry).await.unwrap();
    }
    let s = postgres::statement::<Account, Kind>(
        &pool,
        &Account::Processor,
        eur(0).currency,
        day(1)..day(9),
    )
    .await;
    assert!(matches!(s, Err(Error::Overflow)), "{s:?}");
    // Summed in the database, the total fits again.
    assert_eq!(balance(&pool, Account::Processor).await, i64::MAX);
}
