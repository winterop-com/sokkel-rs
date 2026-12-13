//! A marketplace's books in Postgres: a buyer pays for an order, the
//! platform keeps its commission, one item is refunded, and the seller is
//! paid out what they are owed. Then the balances, and the seller's
//! statement.
//!
//! It works in a schema of its own, made and dropped by the run, so the
//! database is left as it was.
//!
//! ```sh
//! DATABASE_URL=postgres://localhost/scratch cargo run --example marketplace
//! ```

use std::borrow::Cow;
use std::str::FromStr;

use chrono::{Duration, Utc};
use sokkel_ledger::postgres;
use sokkel_ledger::{AccountKey, Entry, EntryKind, Posting};
use sokkel_money::{Currency, Money};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{AssertSqlSafe, PgPool};

/// Where money sits. An amount posted to an account is what moved into
/// it; a seller's positive balance is what the platform owes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Account {
    /// Money in from buyers through the card processor, and back out.
    Payments,
    /// The platform's commission.
    Commission,
    /// What the platform owes a seller.
    Seller(u32),
    /// Money paid out to sellers.
    Payouts,
}

impl AccountKey for Account {
    fn key(&self) -> Cow<'_, str> {
        match self {
            Account::Payments => "payments".into(),
            Account::Commission => "commission".into(),
            Account::Seller(id) => format!("seller:{id}").into(),
            Account::Payouts => "payouts".into(),
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "payments" => Some(Account::Payments),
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
    Order,
    Refund,
    Payout,
}

impl EntryKind for Kind {
    fn name(&self) -> &str {
        match self {
            Kind::Order => "order",
            Kind::Refund => "refund",
            Kind::Payout => "payout",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [Kind::Order, Kind::Refund, Kind::Payout]
            .into_iter()
            .find(|k| k.name() == name)
    }
}

/// The platform's commission, in basis points: 15 %.
const COMMISSION_BP: u64 = 1_500;

/// `amount` paid for a seller's goods, divided between the seller and the
/// commission so the parts add up to it.
fn divide(amount: Money) -> Result<(Money, Money)> {
    let parts = amount.allocate(&[10_000 - COMMISSION_BP, COMMISSION_BP])?;
    Ok((parts[0], parts[1]))
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

async fn run(pool: &PgPool) -> Result<()> {
    postgres::MIGRATOR.run(pool).await?;
    let eur = Currency::parse("EUR")?;
    let seller = Account::Seller(7);
    let start = Utc::now();

    // The buyer pays 120.00 for two items: 100.00 and 20.00. The
    // order's entry commits in the same transaction as the order itself.
    let paid = Money::from_decimal("120.00", eur)?;
    let (earned, commission) = divide(paid)?;
    let order = Entry::new(
        Kind::Order,
        [
            Posting::new(Account::Payments, paid.negated()),
            Posting::new(seller, earned),
            Posting::new(Account::Commission, commission),
        ],
    )?
    .with_idempotency_key("order:5001")
    .with_metadata("order", "5001")
    .with_time(start);
    let mut tx = pool.begin().await?;
    // ... the order's own rows would be written here, in `tx` ...
    let order_id = postgres::record(&mut *tx, &order).await?.id();
    tx.commit().await?;
    println!("Order 5001 paid: {paid}, the seller earns {earned}, commission {commission}");

    // A retry of the same request records nothing new.
    let again = postgres::record(pool, &order).await?;
    println!("Recorded again: duplicate = {}", again.is_duplicate());

    // The 20.00 item comes back: a refund that undoes that part of the
    // order, the seller and the platform each giving back their share.
    let returned = Money::from_decimal("20.00", eur)?;
    let (seller_part, commission_part) = divide(returned)?;
    let refund = Entry::new(
        Kind::Refund,
        [
            Posting::new(Account::Payments, returned),
            Posting::new(seller, seller_part.negated()),
            Posting::new(Account::Commission, commission_part.negated()),
        ],
    )?
    .with_reverses(order_id)
    .with_idempotency_key("order:5001:refund:1")
    .with_metadata("order", "5001")
    .with_time(start + Duration::hours(2));
    postgres::record(pool, &refund).await?;
    println!("Item refunded: {returned} back to the buyer");

    // Pay every seller what they are owed.
    for owed in postgres::balances::<Account>(pool, "seller:").await? {
        if !owed.amount.is_positive() {
            continue;
        }
        let payout = Entry::new(
            Kind::Payout,
            [
                Posting::new(owed.account, owed.amount.negated()),
                Posting::new(Account::Payouts, owed.amount),
            ],
        )?
        .with_idempotency_key(format!("payout:{}:2027-w14", owed.account.key()))
        .with_time(start + Duration::days(1));
        postgres::record(pool, &payout).await?;
        println!("Paid out {} to {}", owed.amount, owed.account.key());
    }

    println!("\nBalances:");
    for b in postgres::balances::<Account>(pool, "").await? {
        println!("  {:<12} {:>12}", b.account.key(), b.amount.to_string());
    }

    let statement =
        postgres::statement::<Account, Kind>(pool, &seller, eur, start..start + Duration::days(7))
            .await?;
    println!("\nStatement of {}:", seller.key());
    println!("  {:<28} {:>12}", "opening", statement.opening.to_string());
    for line in &statement.lines {
        println!(
            "  {} {:<8} {:>12} {:>12}",
            line.time.format("%Y-%m-%d %H:%M"),
            line.kind.name(),
            line.amount.to_string(),
            line.balance.to_string()
        );
    }
    println!("  {:<28} {:>12}", "closing", statement.closing.to_string());
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let url = std::env::var("DATABASE_URL").map_err(|_| "set DATABASE_URL")?;
    let admin = PgPool::connect(&url).await?;
    let schema = format!("ledger_example_{}", std::process::id());
    sqlx::query(AssertSqlSafe(format!("CREATE SCHEMA {schema}")))
        .execute(&admin)
        .await?;
    let options = PgConnectOptions::from_str(&url)?.options([("search_path", schema.as_str())]);
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await?;
    let result = run(&pool).await;
    pool.close().await;
    sqlx::query(AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE")))
        .execute(&admin)
        .await?;
    result
}
