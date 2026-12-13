//! Money as an integer count of a currency's minor unit (cents, øre; some
//! currencies have none), with the currency it is in.
//!
//! An amount is never a float and never a bare number. [`Money`] is an
//! `i64` of minor units with its [`Currency`], and two amounts are added,
//! compared or taken from each other only in the same currency. Dividing
//! an amount gives parts that add back up to it, to the unit. How many
//! decimals a currency has is ISO 4217's: 2 for USD and NOK, 0 for VND and
//! JPY, 3 for KWD.
//!
//! - [Quick start](#quick-start)
//! - [Currencies](#currencies)
//! - [Arithmetic](#arithmetic)
//! - [Dividing an amount](#dividing-an-amount)
//! - [Basis points and rounding](#basis-points-and-rounding)
//! - [Writing and reading amounts](#writing-and-reading-amounts)
//! - [JSON](#json)
//! - [Features](#features)
//!
//! Runnable programs are in the crate's `examples/` directory:
//! `cargo run --example split_bill`, and likewise `price_list`.
//!
//! # Quick start
//!
//! ```
//! use sokkel_money::{Currency, Money};
//!
//! let eur = Currency::parse("EUR")?;
//! let coffee = Money::new(350, eur); // 3.50 EUR
//! let bill = coffee.times(3).plus(Money::new(1_200, eur))?;
//! assert_eq!(bill.to_string(), "22.50 EUR");
//!
//! // Shared by three people: the parts add back up to the bill.
//! let shares = bill.split(3)?;
//! assert_eq!(shares, [Money::new(750, eur); 3]);
//! assert_eq!(Money::sum(eur, shares)?, bill);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Currencies
//!
//! A [`Currency`] is an ISO 4217 currency that has a minor unit: funds,
//! precious metals and testing codes (`XAU`, `XDR`, `XTS`) are refused,
//! since nobody pays in them. [`Currency::exponent`] is how many decimals
//! it has, and [`Currency::all`] lists every current one, for a picker.
//!
//! ```
//! use sokkel_money::Currency;
//!
//! let jpy: Currency = "JPY".parse()?;
//! assert_eq!((jpy.code(), jpy.exponent(), jpy.minor_per_major()), ("JPY", 0, 1));
//! assert!(Currency::parse("XAU").is_err());
//! # Ok::<(), sokkel_money::NotACurrency>(())
//! ```
//!
//! # Arithmetic
//!
//! Adding, subtracting and comparing return a `Result`: amounts in two
//! currencies give a [`CurrencyMismatch`], which is a bug in the caller,
//! never a rate to convert at. Results saturate at the ends of `i64`
//! rather than wrap. Multiplying by a count, negating and the sign tests
//! cannot mix currencies, so they return the amount directly.
//!
//! ```
//! use sokkel_money::{Currency, CurrencyMismatch, Money};
//!
//! let (eur, usd) = (Currency::parse("EUR")?, Currency::parse("USD")?);
//! let price = Money::new(1_000, eur);
//! assert_eq!(price.minus(Money::new(250, eur))?, Money::new(750, eur));
//! assert_eq!(price.exceeds(Money::new(999, eur))?, true);
//! assert_eq!(price.min(Money::new(600, eur))?, Money::new(600, eur));
//! assert_eq!(price.plus(Money::new(1, usd)), Err(CurrencyMismatch(eur, usd)));
//! assert_eq!(price.negated().abs(), price);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Dividing an amount
//!
//! Dividing money by rounding each part on its own loses or invents units:
//! a third of 1.00 three times is 0.99. [`Money::allocate`] divides in
//! proportion to weights and [`Money::split`] into equal parts, and both
//! always add back up to the amount, by the largest remainder method: each
//! part is first rounded toward zero, and the few units left over go to
//! the parts that lost the most, the earlier part first on a tie.
//!
//! ```
//! use sokkel_money::{Currency, Money};
//!
//! let eur = Currency::parse("EUR")?;
//! let sale = Money::new(1_999, eur);
//! // A seller's 80 % and a marketplace's 20 %, to the cent.
//! let [seller, marketplace] = sale.allocate(&[8_000, 2_000])?[..] else { unreachable!() };
//! assert_eq!((seller.minor, marketplace.minor), (1_599, 400));
//! assert_eq!(seller.plus(marketplace)?, sale);
//!
//! assert!(sale.allocate(&[0, 0]).is_err(), "nothing to divide by");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The same is available on bare `i64` minor units as [`allocate`].
//!
//! # Basis points and rounding
//!
//! Rates are basis points, integers where 10 000 ([`WHOLE_BP`]) is the
//! whole: 1 500 is 15 %. [`Money::share_bp`] takes that share of an
//! amount, and [`Money::rounded_to`] rounds to a step, such as whole
//! units for a price shown without decimals. Both round half away from
//! zero, the way people round by hand, and that is the one rounding this
//! crate does: to divide an amount without losing units, allocate it.
//!
//! ```
//! use sokkel_money::{Currency, Money};
//!
//! let nok = Currency::parse("NOK")?;
//! let price = Money::new(23_449, nok);
//! assert_eq!(price.share_bp(2_500), Money::new(5_862, nok)); // 58.6225 rounds to 58.62
//! assert_eq!(price.rounded_to(100), Money::new(23_400, nok)); // whole kroner
//! # Ok::<(), sokkel_money::NotACurrency>(())
//! ```
//!
//! [`share_bp`] and [`round_to`] do the same on bare `i64` minor units.
//!
//! # Writing and reading amounts
//!
//! `Display` writes the major units with the currency's decimals and its
//! code, for logs and messages; [`Money::decimal`] writes the number
//! alone, and [`Money::from_decimal`] reads it back, refusing more
//! decimals than the currency has rather than rounding. Writing money for
//! people (grouping, symbols, their language's decimal mark) is the job
//! of the app that shows it.
//!
//! ```
//! use sokkel_money::{Currency, Money};
//!
//! let kwd = Currency::parse("KWD")?;
//! let fee = Money::from_decimal("1.25", kwd)?;
//! assert_eq!(fee.minor, 1_250);
//! assert_eq!(fee.decimal(), "1.250");
//! assert_eq!(fee.to_string(), "1.250 KWD");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # JSON
//!
//! With serde, [`Money`] is `{"minor": 12900, "currency": "NOK"}` and a
//! [`Currency`] its code. Reading refuses a code that is not a currency.
//!
//! ```
//! use sokkel_money::Money;
//!
//! let price: Money = serde_json::from_str(r#"{"minor":85000,"currency":"VND"}"#)?;
//! assert_eq!(price.to_string(), "85000 VND");
//! assert!(serde_json::from_str::<Money>(r#"{"minor":1,"currency":"XAU"}"#).is_err());
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! # Features
//!
//! - `utoipa`: an OpenAPI schema for [`Money`] and [`Currency`] (both
//!   implement `utoipa::ToSchema`), so an API that sends money documents
//!   it.
//!
//! The dependencies are `iso_currency` (the ISO 4217 table) and `serde`.
//!
//! Not included: exchange rates and conversion, arbitrary-precision
//! decimals (an amount is whole minor units), and formatting by locale.

#![warn(missing_docs, clippy::pedantic)]
#![allow(
    clippy::module_name_repetitions,
    clippy::missing_errors_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::doc_markdown
)]

mod currency;
mod decimal;
mod minor;
mod money;

pub use currency::{Currency, NotACurrency};
pub use decimal::ParseAmountError;
pub use minor::{NoWeights, WHOLE_BP, allocate, round_to, share_bp};
pub use money::{CurrencyMismatch, Money};
