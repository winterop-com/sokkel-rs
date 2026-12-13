//! A price list in several currencies: each currency's decimals, prices
//! rounded to a step people expect, a discount in basis points, and the
//! amounts as JSON the way an API sends them.
//!
//! ```sh
//! cargo run --example price_list
//! ```

use std::collections::BTreeMap;

use sokkel_money::{Currency, Money};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Base prices in minor units, and the step each market rounds to.
    let markets = [
        ("NOK", 24_949, 100),
        ("VND", 129_449, 1_000),
        ("KWD", 3_127, 50),
    ];

    let mut totals: BTreeMap<Currency, Money> = BTreeMap::new();
    for (code, minor, step) in markets {
        let currency = Currency::parse(code)?;
        let list = Money::new(minor, currency).rounded_to(step);
        let sale = list.minus(list.share_bp(2_000))?.rounded_to(step); // 20 % off
        println!(
            "{:<20} {} decimals  list {list:>14}  sale {sale:>14}",
            currency.name(),
            currency.exponent(),
        );
        let total = totals.entry(currency).or_insert(Money::zero(currency));
        *total = total.plus(sale)?;
    }

    // Amounts never add across currencies: one total each.
    println!(
        "{}",
        serde_json::to_string_pretty(&totals.values().collect::<Vec<_>>())?
    );

    // Adding two currencies is refused, not converted.
    let nok = Money::new(100, Currency::parse("NOK")?);
    let vnd = Money::new(100, Currency::parse("VND")?);
    if let Err(mismatch) = nok.plus(vnd) {
        println!("{mismatch}");
    }
    Ok(())
}
