//! Building entries with no database: accounts as an enum, a sale split
//! three ways, a refusal of postings that do not balance, an exchange in
//! two currencies, and a reversal that leaves every account as it was.
//!
//! ```sh
//! cargo run --example entries
//! ```

use std::borrow::Cow;
use std::collections::BTreeMap;

use sokkel_ledger::{AccountKey, Entry, Posting};
use sokkel_money::{Currency, Money};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Account {
    /// The bank account money comes into.
    Bank,
    /// What the shop earned.
    Revenue,
    /// Value added tax collected, owed to the state.
    VatOwed,
    /// Money between currencies.
    Exchange,
}

impl AccountKey for Account {
    fn key(&self) -> Cow<'_, str> {
        Cow::Borrowed(match self {
            Account::Bank => "bank",
            Account::Revenue => "revenue",
            Account::VatOwed => "vat_owed",
            Account::Exchange => "exchange",
        })
    }

    fn from_key(key: &str) -> Option<Self> {
        [
            Account::Bank,
            Account::Revenue,
            Account::VatOwed,
            Account::Exchange,
        ]
        .into_iter()
        .find(|a| a.key() == key)
    }
}

fn print(title: &str, entry: &Entry<Account, &str>) {
    println!("{title} ({}):", entry.kind());
    for p in entry.postings() {
        println!("  {:<10} {:>14}", p.account.key(), p.amount.to_string());
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let nok = Currency::parse("NOK")?;
    let eur = Currency::parse("EUR")?;

    // A sale of 1 250.00 NOK with 25 % VAT included: the VAT is a fifth.
    let price = Money::from_decimal("1250", nok)?;
    let [revenue, vat] = price.allocate(&[4, 1])?[..] else {
        unreachable!("two weights, two parts")
    };
    let sale = Entry::new(
        "sale",
        [
            Posting::new(Account::Bank, price),
            Posting::new(Account::Revenue, revenue.negated()),
            Posting::new(Account::VatOwed, vat.negated()),
        ],
    )?
    .with_idempotency_key("invoice:2027-0001")
    .with_metadata("invoice", "2027-0001");
    print("A sale", &sale);

    // A slip: the VAT line one krone short. No entry is made.
    let slip = Entry::new(
        "sale",
        [
            Posting::new(Account::Bank, price),
            Posting::new(Account::Revenue, revenue.negated()),
            Posting::new(Account::VatOwed, Money::new(-(vat.minor - 100), nok)),
        ],
    );
    match slip {
        Ok(_) => println!("\nThe slip was accepted (it should not be)"),
        Err(e) => println!("\nThe slip is refused: {e}"),
    }

    // Selling the kroner for euros at the bank's rate: each currency
    // balances on its own, through the exchange account.
    let exchange = Entry::new(
        "exchange",
        [
            Posting::new(Account::Bank, price.negated()),
            Posting::new(Account::Exchange, price),
            Posting::new(Account::Exchange, Money::new(-10_712, eur)),
            Posting::new(Account::Bank, Money::new(10_712, eur)),
        ],
    )?;
    println!();
    print("An exchange", &exchange);

    // Had the sale been a mistake, a reversal would undo it, and the
    // history would keep both.
    let undo = sale.reversal("void");
    println!();
    print("Its reversal", &undo);

    let mut balances: BTreeMap<(Account, Currency), i64> = BTreeMap::new();
    for entry in [&sale, &undo] {
        for p in entry.postings() {
            *balances.entry((p.account, p.amount.currency)).or_default() += p.amount.minor;
        }
    }
    println!("\nBalances after the sale and its reversal:");
    for ((account, currency), minor) in balances {
        println!(
            "  {:<10} {:>14}",
            account.key(),
            Money::new(minor, currency).to_string()
        );
    }
    Ok(())
}
