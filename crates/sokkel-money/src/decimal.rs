//! Amounts written as decimals of the major unit, such as "129.00".

use std::fmt;

use crate::{Currency, Money};

/// Why text is not an amount in a currency.
///
/// ```
/// use sokkel_money::{Currency, Money, ParseAmountError};
///
/// let nok = Currency::parse("NOK")?;
/// assert_eq!(Money::from_decimal("1.234", nok), Err(ParseAmountError::TooManyDecimals { most: 2 }));
/// assert_eq!(Money::from_decimal("12,50", nok), Err(ParseAmountError::NotANumber));
/// # Ok::<(), sokkel_money::NotACurrency>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseAmountError {
    /// The text is not digits with at most one `.` and a leading `-`. It
    /// is empty, or has a comma, a space or a currency symbol.
    NotANumber,
    /// More decimals than the currency has minor units for.
    TooManyDecimals {
        /// How many decimals the currency has.
        most: u8,
    },
    /// Too large for 64-bit minor units.
    TooLarge,
}

impl fmt::Display for ParseAmountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseAmountError::NotANumber => {
                f.write_str("not an amount: write digits with a `.` for decimals, such as 12.50")
            }
            ParseAmountError::TooManyDecimals { most: 0 } => {
                f.write_str("the currency has no decimals")
            }
            ParseAmountError::TooManyDecimals { most } => {
                write!(f, "the currency has at most {most} decimals")
            }
            ParseAmountError::TooLarge => f.write_str("the amount is too large"),
        }
    }
}

impl std::error::Error for ParseAmountError {}

impl Money {
    /// The amount in major units with exactly the currency's decimals and
    /// no code. It is "129.00" for 12 900 NOK, "85000" for 85 000 VND, and
    /// "-0.005" for -5 KWD. Use it for the value of a form field, or the
    /// number part of a message.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// assert_eq!(Money::new(12_900, Currency::parse("NOK")?).decimal(), "129.00");
    /// assert_eq!(Money::new(85_000, Currency::parse("VND")?).decimal(), "85000");
    /// assert_eq!(Money::new(-5, Currency::parse("KWD")?).decimal(), "-0.005");
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn decimal(self) -> String {
        let exponent = u32::from(self.currency.exponent());
        let sign = if self.minor < 0 { "-" } else { "" };
        let units = self.minor.unsigned_abs();
        if exponent == 0 {
            return format!("{sign}{units}");
        }
        let scale = 10u64.pow(exponent);
        format!(
            "{sign}{}.{:0width$}",
            units / scale,
            units % scale,
            width = exponent as usize
        )
    }

    /// The amount that `text` writes in major units of `currency`, such as
    /// "129.5" or "-3". The text is digits, with a leading `-` if
    /// negative. After a `.` it has at most as many decimals as the
    /// currency. Nothing is rounded: an amount that the currency cannot
    /// hold is refused.
    ///
    /// ```
    /// use sokkel_money::{Currency, Money};
    ///
    /// let nok = Currency::parse("NOK")?;
    /// assert_eq!(Money::from_decimal("129.5", nok), Ok(Money::new(12_950, nok)));
    /// assert_eq!(Money::from_decimal("-3", nok), Ok(Money::new(-300, nok)));
    /// assert!(Money::from_decimal("0.001", nok).is_err());
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    pub fn from_decimal(text: &str, currency: Currency) -> Result<Money, ParseAmountError> {
        let (negative, digits) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty()
            || !all_digits(whole)
            || !all_digits(fraction)
            || (digits.contains('.') && fraction.is_empty())
        {
            return Err(ParseAmountError::NotANumber);
        }
        let most = currency.exponent();
        if fraction.len() > usize::from(most) {
            return Err(ParseAmountError::TooManyDecimals { most });
        }
        let padded = format!("{whole}{fraction:0<width$}", width = usize::from(most));
        let size: u64 = padded.parse().map_err(|_| ParseAmountError::TooLarge)?;
        let minor = if negative {
            0_i64.checked_sub_unsigned(size)
        } else {
            i64::try_from(size).ok()
        };
        minor
            .map(|minor| Money::new(minor, currency))
            .ok_or(ParseAmountError::TooLarge)
    }
}
