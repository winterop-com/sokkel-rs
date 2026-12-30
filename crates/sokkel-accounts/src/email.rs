//! Email addresses: checked for shape, kept as given, compared normalized.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

/// The text is not an email address. An address has a name, an `@` and a
/// domain with a dot, in at most [`Email::MAX_LEN`] bytes. It has no
/// control character, and no space inside.
///
/// ```
/// use sokkel_accounts::{Email, EmailError};
///
/// assert_eq!(Email::parse("nobody"), Err(EmailError));
/// assert_eq!(EmailError.to_string(), "That is not an email address.");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("That is not an email address.")]
pub struct EmailError;

/// An email address: trimmed, checked for shape, and kept as it was typed.
/// A normalized form beside it is for comparison.
///
/// The check is of shape only (`name@domain.tld`). It does not check that
/// mail reaches the address. Two addresses that differ only in case are
/// the same address here. Equality, order and hash use the
/// [normalized](Email::normalized) form, so `Ada@Example.org` and
/// `ada@example.org` cannot have two accounts. Show the owner the address
/// as typed ([`as_str`](Email::as_str)).
///
/// [`parse`](Email::parse), `FromStr` and `TryFrom` check a new address.
/// Serde reads an address as [`parse_stored`](Email::parse_stored) does,
/// because JSON between services can have the address of an account that
/// exists.
///
/// ```
/// use sokkel_accounts::Email;
///
/// let email = Email::parse("  Ada@Example.org ")?;
/// assert_eq!(email.as_str(), "Ada@Example.org");
/// assert_eq!(email.normalized(), "ada@example.org");
/// assert_eq!(email, Email::parse("ada@example.org")?);
/// # Ok::<(), sokkel_accounts::EmailError>(())
/// ```
#[derive(Clone, Serialize)]
#[serde(into = "String")]
pub struct Email {
    given: String,
    normalized: String,
}

impl Email {
    /// The longest address accepted, in bytes (the limit of SMTP's paths).
    ///
    /// ```
    /// use sokkel_accounts::Email;
    ///
    /// let long = format!("{}@example.org", "a".repeat(Email::MAX_LEN));
    /// assert!(Email::parse(&long).is_err());
    /// ```
    pub const MAX_LEN: usize = 254;

    /// The address in `text`, without the spaces at the ends. It gives
    /// [`EmailError`] when the text does not have the shape of an address,
    /// or when it has a control character or a space inside. A line break
    /// in an address can add a header to a mail.
    ///
    /// ```
    /// use sokkel_accounts::Email;
    ///
    /// assert!(Email::parse("a@b.no").is_ok());
    /// for bad in ["", "a", "@b.no", "a@b", "a@.no", "a b@c.no", "a@b.no\r\nBcc: c@d.no"] {
    ///     assert!(Email::parse(bad).is_err(), "{bad}");
    /// }
    /// ```
    pub fn parse(text: &str) -> Result<Email, EmailError> {
        if text
            .trim()
            .contains(|c: char| c.is_control() || c.is_whitespace())
        {
            return Err(EmailError);
        }
        Email::parse_stored(text)
    }

    /// The address in `text`, as the address of an account that exists. It
    /// permits spaces and control characters inside, which an earlier
    /// version of [`parse`](Email::parse) accepted. Thus an old account
    /// can still sign in, and an administrator can find it. It refuses
    /// U+0000, which no stored address has.
    ///
    /// Use [`parse`](Email::parse) for the address of a new account.
    ///
    /// ```
    /// use sokkel_accounts::Email;
    ///
    /// assert!(Email::parse("ada lovelace@example.org").is_err());
    /// let old = Email::parse_stored("ada lovelace@example.org")?;
    /// assert_eq!(old.as_str(), "ada lovelace@example.org");
    /// assert!(Email::parse_stored("not an address").is_err());
    /// # Ok::<(), sokkel_accounts::EmailError>(())
    /// ```
    pub fn parse_stored(text: &str) -> Result<Email, EmailError> {
        let email = text.trim();
        let shaped = email.len() <= Email::MAX_LEN
            && !email.contains('\0')
            && email.split_once('@').is_some_and(|(name, domain)| {
                !name.is_empty() && domain.contains('.') && !domain.starts_with('.')
            });
        if !shaped {
            return Err(EmailError);
        }
        Ok(Email {
            given: email.to_owned(),
            normalized: Email::normalize(email),
        })
    }

    /// The normalized form of any text, address or not: trimmed and in
    /// lower case. It is for keys that must agree with
    /// [`normalized`](Email::normalized), also for text that does not
    /// parse. The key of a sign-in lockout is an example.
    ///
    /// ```
    /// use sokkel_accounts::Email;
    ///
    /// assert_eq!(Email::normalize(" Ada@Example.ORG "), "ada@example.org");
    /// assert_eq!(Email::normalize(" Not An Address"), "not an address");
    /// ```
    pub fn normalize(text: &str) -> String {
        text.trim().to_lowercase()
    }

    /// The address as it was typed, trimmed.
    ///
    /// ```
    /// use sokkel_accounts::Email;
    ///
    /// assert_eq!(Email::parse(" Ada@example.org ")?.as_str(), "Ada@example.org");
    /// # Ok::<(), sokkel_accounts::EmailError>(())
    /// ```
    pub fn as_str(&self) -> &str {
        &self.given
    }

    /// The address in lower case. Two addresses are compared by it, and
    /// storage keeps it unique.
    ///
    /// ```
    /// use sokkel_accounts::Email;
    ///
    /// assert_eq!(Email::parse("ADA@EXAMPLE.ORG")?.normalized(), "ada@example.org");
    /// # Ok::<(), sokkel_accounts::EmailError>(())
    /// ```
    pub fn normalized(&self) -> &str {
        &self.normalized
    }
}

impl fmt::Debug for Email {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Email").field(&self.given).finish()
    }
}

impl fmt::Display for Email {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.given)
    }
}

impl PartialEq for Email {
    fn eq(&self, other: &Email) -> bool {
        self.normalized == other.normalized
    }
}

impl Eq for Email {}

impl Hash for Email {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.normalized.hash(state);
    }
}

impl PartialOrd for Email {
    fn partial_cmp(&self, other: &Email) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Email {
    fn cmp(&self, other: &Email) -> Ordering {
        self.normalized.cmp(&other.normalized)
    }
}

impl std::str::FromStr for Email {
    type Err = EmailError;

    fn from_str(text: &str) -> Result<Email, EmailError> {
        Email::parse(text)
    }
}

impl TryFrom<String> for Email {
    type Error = EmailError;

    fn try_from(text: String) -> Result<Email, EmailError> {
        Email::parse(&text)
    }
}

impl<'de> Deserialize<'de> for Email {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Email, D::Error> {
        let text = String::deserialize(deserializer)?;
        Email::parse_stored(&text).map_err(serde::de::Error::custom)
    }
}

impl From<Email> for String {
    fn from(email: Email) -> String {
        email.given
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn an_email_needs_a_name_and_a_domain() {
        assert_eq!(Email::parse(" a@b.no ").unwrap().as_str(), "a@b.no");
        for bad in ["", "a", "@b.no", "a@b", "a@.no", "  "] {
            assert_eq!(Email::parse(bad), Err(EmailError), "{bad}");
        }
    }

    #[test]
    fn an_email_has_no_control_character_and_no_space_in_it() {
        for bad in [
            "a\0@b.co",
            "a@b.co\0",
            "a@b.co\r\nBcc: c@d.no",
            "a\n@b.co",
            "a\u{7f}@b.co",
            "a b@c.no",
            "a@b .no",
            "a\u{a0}b@c.no",
        ] {
            assert_eq!(Email::parse(bad), Err(EmailError), "{bad:?}");
        }
        assert!(Email::parse("j\u{f8}rgen@b\u{fc}cher.example").is_ok());
    }

    #[test]
    fn at_most_254_bytes() {
        let domain = "@example.org";
        let fits = format!("{}{domain}", "a".repeat(Email::MAX_LEN - domain.len()));
        assert!(Email::parse(&fits).is_ok());
        let over = format!("a{fits}");
        assert_eq!(Email::parse(&over), Err(EmailError));
    }

    #[test]
    fn case_does_not_make_another_address() {
        let a = Email::parse("Ada@Example.org").unwrap();
        let b = Email::parse("ada@example.ORG").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.normalized(), "ada@example.org");
        assert_ne!(a.as_str(), b.as_str());
        let set: std::collections::HashSet<Email> = [a, b].into_iter().collect();
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn json_is_the_address_as_typed_and_is_checked() {
        let email = Email::parse("Ada@example.org").unwrap();
        assert_eq!(
            serde_json::to_string(&email).unwrap(),
            "\"Ada@example.org\""
        );
        assert!(serde_json::from_str::<Email>("\"nope\"").is_err());
        let back: Email = serde_json::from_str("\" Ada@example.org \"").unwrap();
        assert_eq!(back.as_str(), "Ada@example.org");
    }

    #[test]
    fn the_address_of_an_old_account_still_reads() {
        let old = Email::parse_stored(" Ada\tLovelace@example.org ").unwrap();
        assert_eq!(old.as_str(), "Ada\tLovelace@example.org");
        let json = serde_json::to_string(&old).unwrap();
        assert_eq!(serde_json::from_str::<Email>(&json).unwrap(), old);
        assert!(Email::parse_stored("a\0@b.co").is_err());
        assert!(serde_json::from_str::<Email>("\"a\\u0000@b.co\"").is_err());
        assert!("a b@c.no".parse::<Email>().is_err());
        assert!(Email::try_from("a b@c.no".to_owned()).is_err());
    }
}
