# sokkel-money

Money for Rust programs as an integer count of a currency's minor unit,
with the currency it is in. Amounts in two currencies are never added or
compared, dividing an amount always gives parts that add back up to it,
and rates are integer basis points. No floats anywhere.

- [Quick start](#quick-start)
- [Currencies](#currencies)
- [Arithmetic](#arithmetic)
- [Dividing an amount](#dividing-an-amount)
- [Basis points and rounding](#basis-points-and-rounding)
- [Writing and reading amounts](#writing-and-reading-amounts)
- [JSON and OpenAPI](#json-and-openapi)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Compared with rusty-money and iso_currency](#compared-with-rusty-money-and-iso_currency)
- [Not included](#not-included)

The API documentation is a full guide, with a tested example for every
type and method.

## Quick start

```rust
use sokkel_money::{Currency, Money};

let eur = Currency::parse("EUR").unwrap();
let coffee = Money::new(350, eur); // 3.50 EUR
let bill = coffee.times(3).plus(Money::new(1_200, eur)).unwrap();
assert_eq!(bill.to_string(), "22.50 EUR");

// Shared by three people: the parts add back up to the bill.
let shares = bill.split(3).unwrap();
assert_eq!(Money::sum(eur, shares).unwrap(), bill);
```

## Currencies

`Currency` is an ISO 4217 currency that has a minor unit. Funds, precious
metals and testing codes (`XAU`, `XDR`, `XTS`) are refused: nobody pays in
them. `exponent` is the number of decimals (2 for EUR, 0 for JPY and VND, 3
for KWD), `name` the English name, and `Currency::all` every current
currency sorted by code, for a picker. Codes are upper case; `"eur"` is
refused rather than guessed.

## Arithmetic

| Method | Gives | Mixed currencies |
|---|---|---|
| `plus`, `minus` | `Result<Money, CurrencyMismatch>` | refused |
| `compare`, `exceeds`, `min`, `max` | `Result<_, CurrencyMismatch>` | refused |
| `Money::sum(currency, amounts)` | `Result<Money, CurrencyMismatch>` | refused |
| `times`, `negated`, `abs` | `Money` | cannot happen |
| `is_zero`, `is_positive`, `is_negative` | `bool` | cannot happen |

A `CurrencyMismatch` is a bug in the caller, never a rate to convert at.
Results saturate at the ends of `i64` (about 92 quadrillion minor units)
rather than wrap.

## Dividing an amount

Rounding each part on its own loses or invents units: a third of 1.00
three times is 0.99. `allocate` divides in proportion to weights and
`split` into equal parts, and both always add back up, by the largest
remainder method: each part is first rounded toward zero, and the few
units left over go to the parts that lost the most, the earlier part
first on a tie. A negative amount divides as the mirror of the positive
one. Weights that add up to zero are refused (`NoWeights`).

```rust
use sokkel_money::{Currency, Money};

let eur = Currency::parse("EUR").unwrap();
let price = Money::new(1_999, eur);
let parts = price.allocate(&[8_000, 2_000]).unwrap(); // 80 % and 20 %
assert_eq!(parts, [Money::new(1_599, eur), Money::new(400, eur)]);
assert_eq!(Money::new(100, eur).split(3).unwrap(), [Money::new(34, eur), Money::new(33, eur), Money::new(33, eur)]);
```

The tests check, over every amount from -1 000 to 1 000 in 1 to 12 parts,
over 20 000 random weightings and at the ends of `i64`, that the parts add
up, that each is within one unit of its exact share, and that negative
amounts mirror positive ones.

## Basis points and rounding

Rates are basis points, where 10 000 (`WHOLE_BP`) is the whole: 1 500 is
15 %. `share_bp` takes that share of an amount, and `rounded_to` rounds to
a step (100 for whole units of a two-decimal currency). Both round half
away from zero, the way people round by hand; that is the one rounding the
crate does. To divide an amount without losing units, allocate it.

```rust
use sokkel_money::{Currency, Money};

let nok = Currency::parse("NOK").unwrap();
let price = Money::new(23_449, nok);
assert_eq!(price.share_bp(2_500), Money::new(5_862, nok));
assert_eq!(price.rounded_to(100), Money::new(23_400, nok));
```

`share_bp`, `round_to` and `allocate` also exist as functions on bare `i64`
minor units, for code that keeps the currency elsewhere.

## Writing and reading amounts

`Display` writes the major units with exactly the currency's decimals and
its code (`129.00 NOK`, `85000 VND`, `-0.005 KWD`), for logs and messages;
widths and alignment apply. `decimal()` writes the number alone, and
`Money::from_decimal` reads it back, refusing more decimals than the
currency has rather than rounding. Writing money for people (grouping,
symbols, the reader's decimal mark) belongs to the user interface.

## JSON and OpenAPI

With serde, `Money` is `{"minor": 12900, "currency": "NOK"}` and a
`Currency` its code; reading refuses a code that is not a currency, and a
fractional `minor`. The `utoipa` feature adds `ToSchema` for both, so an
API documents the shape.

## Examples

Runnable programs in [`examples/`](examples):

| Example | Shows |
|---|---|
| `split_bill` | Lines added up, a service charge in basis points, equal and weighted shares; `cargo run --example split_bill -- 7` |
| `price_list` | Several currencies and their decimals, rounding to a step, a discount, totals per currency as JSON, a refused mix |

## Features and dependencies

- `utoipa`: OpenAPI schemas for `Money` and `Currency`.

The dependencies are `iso_currency` (the ISO 4217 table) and `serde`.

## Compared with rusty-money and iso_currency

- [rusty-money](https://docs.rs/rusty-money) keeps amounts as
  `rust_decimal` values, formats by locale, converts with exchange rates
  and has crypto currencies. This crate keeps whole minor units in an
  `i64`, which is what a database column and a JSON integer hold without
  loss, and leaves formatting for people to the user interface.
- [iso_currency](https://docs.rs/iso_currency) is the table this crate
  reads; it has no amounts.
- Both rusty-money and this crate allocate by weights; this crate's
  allocation is tested to add up at the ends of the `i64` range and with
  weights up to `u64::MAX`.

## Not included

Exchange rates and conversion, arbitrary-precision decimals, rounding
modes other than half away from zero, and formatting by locale.
