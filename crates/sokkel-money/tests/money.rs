//! The rules money keeps, checked over ranges of amounts and weights: a
//! division always adds back up, never gives a part more than a unit off
//! its exact share, and mirrors for negative amounts.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sokkel_money::{
    Currency, CurrencyMismatch, Money, NoWeights, ParseAmountError, allocate, round_to, share_bp,
};

fn c(code: &str) -> Currency {
    Currency::parse(code).unwrap()
}

/// A small deterministic generator, so the ranges below reach odd values
/// without a dependency.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
}

/// Every rule of a division of `amount` by `weights`.
fn check_division(amount: i64, weights: &[u64]) {
    let parts = allocate(amount, weights).unwrap();
    assert_eq!(parts.len(), weights.len());
    let sum: i128 = parts.iter().map(|&p| i128::from(p)).sum();
    assert_eq!(
        sum,
        i128::from(amount),
        "{amount} by {weights:?}: {parts:?}"
    );
    let total: u128 = weights.iter().map(|&w| u128::from(w)).sum();
    for (&part, &w) in parts.iter().zip(weights) {
        // Within one unit of the exact share, and never past it the wrong way.
        let exact = i128::from(amount) * i128::from(w);
        let total = i128::try_from(total).unwrap();
        let floor = exact / total;
        let part = i128::from(part);
        assert!(
            part == floor || part == floor + exact.signum(),
            "{amount} by {weights:?}: {part} is not next to {exact}/{total}"
        );
        if w == 0 {
            assert_eq!(part, 0);
        }
        assert!(part.signum() * i128::from(amount).signum() >= 0);
    }
    if amount != i64::MIN {
        let mirrored = allocate(-amount, weights).unwrap();
        let negated: Vec<i64> = parts.iter().map(|p| -p).collect();
        assert_eq!(mirrored, negated, "{amount} by {weights:?}");
    }
}

#[test]
fn equal_splits_add_up_for_every_small_amount_and_count() {
    for amount in -1_000..=1_000 {
        for n in 1..=12 {
            check_division(amount, &vec![1; n]);
            let parts = Money::new(amount, c("EUR")).split(n).unwrap();
            let (lo, hi) = (
                parts.iter().map(|p| p.minor).min().unwrap(),
                parts.iter().map(|p| p.minor).max().unwrap(),
            );
            assert!(hi - lo <= 1, "{amount} in {n}: {parts:?}");
            // The larger parts come first.
            assert!(
                parts
                    .windows(2)
                    .all(|w| w[0].minor.abs() >= w[1].minor.abs()),
                "{amount} in {n}"
            );
        }
    }
}

#[test]
fn weighted_divisions_add_up() {
    let mut rng = Lcg(7);
    for _ in 0..20_000 {
        let n = usize::try_from(rng.next() % 6).unwrap() + 1;
        let weights: Vec<u64> = (0..n).map(|_| rng.next() % 10_001).collect();
        if weights.iter().all(|&w| w == 0) {
            continue;
        }
        let amount = i64::try_from(rng.next() % 2_000_001).unwrap() - 1_000_000;
        check_division(amount, &weights);
    }
}

#[test]
fn divisions_at_the_ends_of_the_range_add_up() {
    let weights: [&[u64]; 4] = [
        &[1, 1, 1],
        &[u64::MAX, 1],
        &[u64::MAX, u64::MAX, 3],
        &[0, 7],
    ];
    for amount in [i64::MAX, i64::MAX - 1, i64::MIN, i64::MIN + 1, 0, 1, -1] {
        for w in weights {
            check_division(amount, w);
        }
    }
}

#[test]
fn nothing_to_divide_by_is_refused() {
    assert_eq!(allocate(100, &[]), Err(NoWeights));
    assert_eq!(allocate(100, &[0]), Err(NoWeights));
    assert_eq!(Money::new(100, c("EUR")).split(0), Err(NoWeights));
}

#[test]
fn a_currency_is_one_money_can_be_in() {
    assert_eq!(c("NOK").exponent(), 2);
    assert_eq!(c("VND").exponent(), 0);
    assert_eq!(c("KWD").exponent(), 3);
    assert!(Currency::parse("nok").is_err(), "codes are upper case");
    for no in ["XAU", "XDR", "BOV", "XTS", "ABC", ""] {
        assert!(Currency::parse(no).is_err(), "{no}");
    }
    let all = Currency::all();
    assert!(all.len() > 140, "{}", all.len());
    assert!(all.windows(2).all(|w| w[0] < w[1]), "ordered by code");
}

#[test]
fn money_is_written_as_minor_units_and_its_currency() {
    let price = Money::new(85_000, c("VND"));
    let json = serde_json::to_string(&price).unwrap();
    assert_eq!(json, r#"{"minor":85000,"currency":"VND"}"#);
    assert_eq!(serde_json::from_str::<Money>(&json).unwrap(), price);
    assert!(serde_json::from_str::<Money>(r#"{"minor":1,"currency":"XAU"}"#).is_err());
    assert!(serde_json::from_str::<Money>(r#"{"minor":1.5,"currency":"EUR"}"#).is_err());
    assert_eq!(Money::new(12_900, c("NOK")).to_string(), "129.00 NOK");
    assert_eq!(Money::new(-5, c("KWD")).to_string(), "-0.005 KWD");
    assert_eq!(price.to_string(), "85000 VND");
    assert_eq!(
        Money::new(i64::MIN, c("EUR")).decimal(),
        "-92233720368547758.08"
    );
}

#[test]
fn decimals_read_back_what_they_write() {
    for code in ["NOK", "VND", "KWD"] {
        for minor in (-20_000..=20_000).step_by(7).chain([i64::MAX, i64::MIN]) {
            let m = Money::new(minor, c(code));
            assert_eq!(Money::from_decimal(&m.decimal(), m.currency), Ok(m), "{m}");
        }
    }
    let nok = c("NOK");
    assert_eq!(Money::from_decimal("7", nok), Ok(Money::new(700, nok)));
    assert_eq!(Money::from_decimal("-0.5", nok), Ok(Money::new(-50, nok)));
    for bad in ["", "-", ".5", "5.", "1.2.3", "+1", " 1", "1e3", "١"] {
        assert_eq!(
            Money::from_decimal(bad, nok),
            Err(ParseAmountError::NotANumber),
            "{bad:?}"
        );
    }
    assert_eq!(
        Money::from_decimal("1.5", c("VND")),
        Err(ParseAmountError::TooManyDecimals { most: 0 })
    );
    assert_eq!(
        Money::from_decimal("92233720368547758.08", c("EUR")),
        Err(ParseAmountError::TooLarge)
    );
}

#[test]
fn arithmetic_stays_in_one_currency() {
    let (nok, vnd) = (c("NOK"), c("VND"));
    let a = Money::new(1_000, nok);
    assert_eq!(a.plus(Money::new(250, nok)), Ok(Money::new(1_250, nok)));
    assert_eq!(a.minus(Money::new(250, nok)), Ok(Money::new(750, nok)));
    assert_eq!(a.plus(Money::new(1, vnd)), Err(CurrencyMismatch(nok, vnd)));
    assert_eq!(a.exceeds(Money::new(999, nok)), Ok(true));
    assert!(a.exceeds(Money::new(1, vnd)).is_err());
    assert!(a.min(Money::new(1, vnd)).is_err());
    assert_eq!(
        Money::sum(nok, [a, Money::new(1, vnd)]),
        Err(CurrencyMismatch(nok, vnd))
    );
    assert_eq!(a.share_bp(2_500), Money::new(250, nok));
    assert_eq!(
        Money::new(12_949, vnd).rounded_to(1_000),
        Money::new(13_000, vnd)
    );
    assert_eq!(a.negated().minor, -1_000);
    assert_eq!(
        Money::new(i64::MAX, nok).plus(a),
        Ok(Money::new(i64::MAX, nok))
    );
    assert_eq!(
        Money::new(i64::MIN, nok).negated(),
        Money::new(i64::MAX, nok)
    );
}

#[test]
fn rounds_to_steps_and_takes_shares() {
    assert_eq!(round_to(12_949, 100), 12_900);
    assert_eq!(round_to(12_950, 100), 13_000);
    assert_eq!(round_to(-150, 100), -200);
    assert_eq!(round_to(7, 1), 7);
    assert_eq!(round_to(7, -3), 7);
    assert_eq!(round_to(i64::MAX, 100), i64::MAX - 7);
    assert_eq!(round_to(i64::MAX, 1_000), i64::MAX, "saturates");
    assert_eq!(round_to(i64::MIN, 1_000), i64::MIN, "saturates");
    assert_eq!(share_bp(10_000, 2_500), 2_500);
    assert_eq!(share_bp(333, 5_000), 167);
    assert_eq!(share_bp(-333, 5_000), -167);
    assert_eq!(share_bp(i64::MAX, 20_000), i64::MAX, "saturates");
    // Rounding shares on their own can lose a unit; allocating cannot.
    assert_eq!(share_bp(100, 3_333) * 3, 99);
    assert_eq!(
        allocate(100, &[3_333, 3_333, 3_334])
            .unwrap()
            .iter()
            .sum::<i64>(),
        100
    );
}
