//! A restaurant bill: lines added up, a service charge in basis points,
//! and the total shared by the table in parts that add back up to it.
//!
//! ```sh
//! cargo run --example split_bill
//! cargo run --example split_bill -- 7   # seven people
//! ```

use sokkel_money::{Currency, Money};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let people: usize = std::env::args().nth(1).map_or(Ok(3), |a| a.parse())?;
    let currency = Currency::parse("EUR")?;

    // Prices in major units, read as the currency allows.
    let lines = [
        ("Soup", "8.50", 2),
        ("Fish", "24.90", 1),
        ("Bread", "3.20", 3),
    ];
    let mut bill = Vec::new();
    for (name, price, count) in lines {
        let price = Money::from_decimal(price, currency)?;
        let line = price.times(count);
        println!("{count} x {name:<6} {line:>14}");
        bill.push(line);
    }
    let food = Money::sum(currency, bill)?;
    let service = food.share_bp(1_250); // 12.5 %
    let total = food.plus(service)?;
    println!("{:<10} {food:>14}", "Food");
    println!("{:<10} {service:>14}", "Service");
    println!("{:<10} {total:>14}", "Total");

    // Equal shares: whoever comes first pays the odd unit.
    let shares = total.split(people)?;
    for (i, share) in shares.iter().enumerate() {
        println!("Person {} pays {share}", i + 1);
    }
    assert_eq!(Money::sum(currency, shares)?, total);

    // Or by what each ordered: weights in minor units of their food.
    let by_order = total.allocate(&[1_700, 2_490, 960])?;
    let names = ["Ada", "Bo", "Cy"];
    for (name, share) in names.iter().zip(&by_order) {
        println!("{name} pays {share}");
    }
    assert_eq!(Money::sum(currency, by_order)?, total);
    Ok(())
}
