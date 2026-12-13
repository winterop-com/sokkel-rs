//! An amount of money, and its arithmetic.

use std::cmp::Ordering;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::Currency;
use crate::minor::{self, NoWeights};

/// Two amounts in different currencies were added, compared or taken
/// from each other: a bug in the caller, never a rate to convert at.
///
/// ```
/// use sokkel_money::{Currency, CurrencyMismatch, Money};
///
/// let (eur, usd) = (Currency::parse("EUR")?, Currency::parse("USD")?);
/// let error = Money::new(100, eur).plus(Money::new(100, usd)).unwrap_err();
/// assert_eq!(error, CurrencyMismatch(eur, usd));
/// assert_eq!(error.to_string(), "EUR and USD are different currencies.");
/// # Ok::<(), sokkel_money::NotACurrency>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurrencyMismatch(pub Currency, pub Currency);

impl fmt::Display for CurrencyMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} and {} are different currencies.", self.0, self.1)
    }
}

impl std::error::Error for CurrencyMismatch {}

/// An amount of money: minor units of a currency.
///
/// A value object: two amounts are equal when both parts are, and
/// arithmetic gives new amounts. Amounts in two currencies are never
/// added, taken from each other or compared: those methods return a
/// [`CurrencyMismatch`] instead. Sums saturate at the ends of `i64` (about
/// 92 quadrillion minor units) rather than wrap.
///
/// In JSON it is `{"minor": 12900, "currency": "NOK"}`: an integer, so no
/// reader turns it into a float on the way.
///
/// ```
/// use sokkel_money::{Currency, Money};
///
/// let nok = Currency::parse("NOK")?;
/// let price = Money::new(12_900, nok);
/// let total = price.times(3).plus(Money::new(500, nok))?;
/// assert_eq!(total.to_string(), "392.00 NOK");
/// assert_eq!(serde_json::to_string(&total)?, r#"{"minor":39200,"currency":"NOK"}"#);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(
    feature = "utoipa",
    derive(utoipa::ToSchema),
    schema(
        description = "An amount of money: minor units of a currency.\n\nA value object: two amounts are equal when both parts are. Arithmetic\ngives new amounts and works only within one currency."
    )
)]
pub struct Money {
    /// Minor units: 12900 NOK is 129.00 kroner; 85000 VND is 85 000 dong.
    pub minor: i64,
    /// The currency, its ISO 4217 code in JSON.
    pub currency: Currency,
}

impl Money {
    /// `minor` units of `currency`.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let price = Money::new(85_000, Currency::parse("VND")?);
    /// assert_eq!(price.minor, 85_000);
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn new(minor: i64, currency: Currency) -> Money {
        Money { minor, currency }
    }

    /// Nothing, in `currency`.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// assert!(Money::zero(Currency::parse("EUR")?).is_zero());
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn zero(currency: Currency) -> Money {
        Money::new(0, currency)
    }

    /// Every amount in `amounts` added up, starting from zero in
    /// `currency`; refused if any is in another currency.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// let lines = [Money::new(250, eur), Money::new(1_000, eur)];
    /// assert_eq!(Money::sum(eur, lines), Ok(Money::new(1_250, eur)));
    /// assert_eq!(Money::sum(eur, []), Ok(Money::zero(eur)));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn sum(
        currency: Currency,
        amounts: impl IntoIterator<Item = Money>,
    ) -> Result<Money, CurrencyMismatch> {
        amounts
            .into_iter()
            .try_fold(Money::zero(currency), Money::plus)
    }

    /// The currency both are in, or the mismatch.
    fn same(self, other: Money) -> Result<Currency, CurrencyMismatch> {
        if self.currency == other.currency {
            Ok(self.currency)
        } else {
            Err(CurrencyMismatch(self.currency, other.currency))
        }
    }

    /// This and `other` together.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// assert_eq!(Money::new(100, eur).plus(Money::new(25, eur)), Ok(Money::new(125, eur)));
    /// assert!(Money::new(100, eur).plus(Money::new(25, Currency::parse("USD")?)).is_err());
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn plus(self, other: Money) -> Result<Money, CurrencyMismatch> {
        let currency = self.same(other)?;
        Ok(Money::new(self.minor.saturating_add(other.minor), currency))
    }

    /// This less `other`.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// assert_eq!(Money::new(100, eur).minus(Money::new(125, eur)), Ok(Money::new(-25, eur)));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn minus(self, other: Money) -> Result<Money, CurrencyMismatch> {
        let currency = self.same(other)?;
        Ok(Money::new(self.minor.saturating_sub(other.minor), currency))
    }

    /// This, `times` over: a unit price times a quantity.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// assert_eq!(Money::new(450, eur).times(3), Money::new(1_350, eur));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn times(self, times: i64) -> Money {
        Money::new(self.minor.saturating_mul(times), self.currency)
    }

    /// How this compares with `other`, in the same currency.
    ///
    /// ```
    /// use std::cmp::Ordering;
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// assert_eq!(Money::new(1, eur).compare(Money::new(2, eur)), Ok(Ordering::Less));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn compare(self, other: Money) -> Result<Ordering, CurrencyMismatch> {
        self.same(other)?;
        Ok(self.minor.cmp(&other.minor))
    }

    /// Whether this is more than `other`.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// assert_eq!(Money::new(1_000, eur).exceeds(Money::new(999, eur)), Ok(true));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn exceeds(self, other: Money) -> Result<bool, CurrencyMismatch> {
        Ok(self.compare(other)? == Ordering::Greater)
    }

    /// The smaller of this and `other`.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// let cap = Money::new(500, eur);
    /// assert_eq!(Money::new(800, eur).min(cap), Ok(cap));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn min(self, other: Money) -> Result<Money, CurrencyMismatch> {
        Ok(if self.compare(other)? == Ordering::Greater {
            other
        } else {
            self
        })
    }

    /// The larger of this and `other`.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// let floor = Money::zero(eur);
    /// assert_eq!(Money::new(-80, eur).max(floor), Ok(floor));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn max(self, other: Money) -> Result<Money, CurrencyMismatch> {
        Ok(if self.compare(other)? == Ordering::Less {
            other
        } else {
            self
        })
    }

    /// Whether this is nothing.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// assert!(!Money::new(1, Currency::parse("EUR")?).is_zero());
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn is_zero(self) -> bool {
        self.minor == 0
    }

    /// Whether this is more than zero.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// assert!(Money::new(1, Currency::parse("EUR")?).is_positive());
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn is_positive(self) -> bool {
        self.minor > 0
    }

    /// Whether this is less than zero: owed rather than held.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// assert!(Money::new(-1, Currency::parse("EUR")?).is_negative());
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn is_negative(self) -> bool {
        self.minor < 0
    }

    /// This amount, the other way: what goes out instead of in.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// assert_eq!(Money::new(1_000, eur).negated(), Money::new(-1_000, eur));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn negated(self) -> Money {
        Money::new(self.minor.saturating_neg(), self.currency)
    }

    /// This amount's size, without its sign.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// assert_eq!(Money::new(-1_000, eur).abs(), Money::new(1_000, eur));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn abs(self) -> Money {
        Money::new(self.minor.saturating_abs(), self.currency)
    }

    /// `basis_points` of this (10 000 is all of it), rounded half away
    /// from zero; see [`share_bp`](crate::share_bp).
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// // 15 % commission on 33.33
    /// assert_eq!(Money::new(3_333, eur).share_bp(1_500), Money::new(500, eur));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn share_bp(self, basis_points: i64) -> Money {
        Money::new(minor::share_bp(self.minor, basis_points), self.currency)
    }

    /// This, rounded to the nearest multiple of `step` minor units (half
    /// away from zero); a step of 1 or less leaves it as it is. A price
    /// rounded to whole kroner is `rounded_to(100)`.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let vnd = Currency::parse("VND")?;
    /// assert_eq!(Money::new(12_949, vnd).rounded_to(1_000), Money::new(13_000, vnd));
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn rounded_to(self, step: i64) -> Money {
        Money::new(minor::round_to(self.minor, step), self.currency)
    }

    /// This divided in proportion to `weights`, in parts that always add
    /// back up to it; see [`allocate`](crate::allocate) for how the units
    /// left over are given out.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// // A sale split 80/20 between a seller and a marketplace.
    /// let parts = Money::new(1_999, eur).allocate(&[8_000, 2_000])?;
    /// assert_eq!(parts, [Money::new(1_599, eur), Money::new(400, eur)]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn allocate(self, weights: &[u64]) -> Result<Vec<Money>, NoWeights> {
        Ok(minor::allocate(self.minor, weights)?
            .into_iter()
            .map(|m| Money::new(m, self.currency))
            .collect())
    }

    /// This divided into `parts` equal parts, as equal as whole minor units
    /// allow: the earlier parts take one unit more when it does not divide
    /// evenly. Refused for zero parts.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let eur = Currency::parse("EUR")?;
    /// let shares = Money::new(1_000, eur).split(3)?;
    /// assert_eq!(shares, [Money::new(334, eur), Money::new(333, eur), Money::new(333, eur)]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn split(self, parts: usize) -> Result<Vec<Money>, NoWeights> {
        self.allocate(&vec![1; parts])
    }
}

impl fmt::Display for Money {
    /// The amount in major units with the currency's decimals and code,
    /// such as "129.00 NOK" or "85000 VND": for logs and messages. Writing
    /// money for people (grouping, symbols, the reader's language) is the
    /// job of the app that shows it.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let m = Money::new(12_900, Currency::parse("NOK")?);
    /// assert_eq!(format!("[{m:>12}]"), "[  129.00 NOK]");
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `pad`, so widths and alignment (`{:>12}`) apply to the whole.
        f.pad(&format!("{} {}", self.decimal(), self.currency))
    }
}
