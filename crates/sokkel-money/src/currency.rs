//! The currency an amount is in.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A currency that money can be in: an ISO 4217 currency with minor units.
///
/// It is always valid. Funds (such as BOV), precious metals and other
/// special codes (XAU, XDR) have no minor unit to count in, so they are
/// refused. In JSON it is its three-letter code.
///
/// ```
/// use sokkel_money::Currency;
///
/// let nok = Currency::parse("NOK")?;
/// assert_eq!(nok.code(), "NOK");
/// assert_eq!(nok.exponent(), 2);
/// assert_eq!(serde_json::to_string(&nok)?, r#""NOK""#);
/// assert!(Currency::parse("XAU").is_err());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
/// It is ordered by code, so per-currency totals in a `BTreeMap` are in
/// the order that people expect.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Currency(iso_currency::Currency);

/// Why a code is not a currency that money can be in. It is not an ISO
/// 4217 code, not in upper case, or has no minor unit (a fund, a metal).
///
/// ```
/// use sokkel_money::{Currency, NotACurrency};
///
/// assert_eq!(Currency::parse("nok"), Err(NotACurrency("nok".to_owned())));
/// assert_eq!(
///     NotACurrency("ABC".to_owned()).to_string(),
///     r#""ABC" is not a currency: use its three-letter ISO 4217 code, such as EUR."#
/// );
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotACurrency(pub String);

impl fmt::Display for NotACurrency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?} is not a currency: use its three-letter ISO 4217 code, such as EUR.",
            self.0
        )
    }
}

impl std::error::Error for NotACurrency {}

impl Currency {
    /// The currency with the ISO 4217 code `code`, such as "VND". Codes
    /// are in upper case, and lower case is refused.
    ///
    /// ```
    /// use sokkel_money::Currency;
    ///
    /// assert_eq!(Currency::parse("VND").map(|c| c.exponent()), Ok(0));
    /// assert!(Currency::parse("vnd").is_err());
    /// ```
    pub fn parse(code: &str) -> Result<Currency, NotACurrency> {
        iso_currency::Currency::from_code(code)
            .filter(|c| c.exponent().is_some() && !c.is_fund() && !c.is_special())
            .map(Currency)
            .ok_or_else(|| NotACurrency(code.to_owned()))
    }

    /// Its three-letter code, such as "NOK".
    ///
    /// ```
    /// use sokkel_money::Currency;
    ///
    /// assert_eq!(Currency::parse("JPY").map(|c| c.code()), Ok("JPY"));
    /// ```
    pub fn code(self) -> &'static str {
        self.0.code()
    }

    /// How many decimals a major unit has. The minor units per major unit
    /// are 10 to this power. It is 2 for NOK, 0 for VND, 3 for KWD.
    ///
    /// ```
    /// use sokkel_money::Currency;
    ///
    /// let digits = |code| Currency::parse(code).map(|c| c.exponent());
    /// assert_eq!((digits("NOK"), digits("VND"), digits("KWD")), (Ok(2), Ok(0), Ok(3)));
    /// ```
    pub fn exponent(self) -> u8 {
        self.0
            .exponent()
            .and_then(|e| u8::try_from(e).ok())
            .unwrap_or(0)
    }

    /// Minor units in one major unit: 100 for NOK, 1 for VND, 1000 for KWD.
    ///
    /// ```
    /// use sokkel_money::Currency;
    ///
    /// assert_eq!(Currency::parse("KWD").map(|c| c.minor_per_major()), Ok(1000));
    /// ```
    pub fn minor_per_major(self) -> i64 {
        10_i64.pow(u32::from(self.exponent()))
    }

    /// Its English name, such as "Vietnamese đồng".
    ///
    /// ```
    /// use sokkel_money::Currency;
    ///
    /// assert_eq!(Currency::parse("NOK").map(|c| c.name()), Ok("Norwegian krone".to_owned()));
    /// ```
    pub fn name(self) -> String {
        self.0.name().to_owned()
    }

    /// Every currency that money can be in, sorted by code. Superseded
    /// currencies are left out.
    ///
    /// ```
    /// use sokkel_money::Currency;
    ///
    /// let all = Currency::all();
    /// assert!(all.iter().any(|c| c.code() == "EUR"));
    /// assert!(all.windows(2).all(|w| w[0].code() < w[1].code()));
    /// ```
    pub fn all() -> Vec<Currency> {
        use iso_currency::IntoEnumIterator;
        let mut all: Vec<Currency> = iso_currency::Currency::iter()
            .filter(|c| c.is_superseded().is_none())
            .filter_map(|c| Currency::parse(c.code()).ok())
            .collect();
        all.sort_by_key(|c| c.code());
        all
    }
}

impl std::str::FromStr for Currency {
    type Err = NotACurrency;

    /// As [`Currency::parse`].
    ///
    /// ```
    /// use sokkel_money::Currency;
    ///
    /// let eur: Currency = "EUR".parse()?;
    /// assert_eq!(eur.code(), "EUR");
    /// # Ok::<(), sokkel_money::NotACurrency>(())
    /// ```
    fn from_str(code: &str) -> Result<Currency, NotACurrency> {
        Currency::parse(code)
    }
}

impl PartialOrd for Currency {
    fn partial_cmp(&self, other: &Currency) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Currency {
    fn cmp(&self, other: &Currency) -> std::cmp::Ordering {
        self.code().cmp(other.code())
    }
}

impl fmt::Debug for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl Serialize for Currency {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.code())
    }
}

impl<'de> Deserialize<'de> for Currency {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Currency, D::Error> {
        let code = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        Currency::parse(&code).map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "utoipa")]
impl utoipa::PartialSchema for Currency {
    fn schema() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
        use utoipa::openapi::schema::{ObjectBuilder, Type};
        ObjectBuilder::new()
            .schema_type(Type::String)
            .pattern(Some("^[A-Z]{3}$"))
            .description(Some(
                "A currency, its three-letter ISO 4217 code, such as `NOK` or `VND`.",
            ))
            .examples(["EUR"])
            .into()
    }
}

#[cfg(feature = "utoipa")]
impl utoipa::ToSchema for Currency {}
