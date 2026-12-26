//! The first-run claim's setup code.

use std::fmt;

use rand::RngExt;
use subtle::ConstantTimeEq;

/// The one-time code that a claim of a fresh installation needs.
///
/// A fresh installation has no accounts, so no person can sign in to make
/// the first administrator. The first person to finish setup would get
/// that account. This is safe on a laptop, but not on a server that the
/// internet can reach. Thus the server makes a code at start-up, or takes
/// one from its settings. It prints the code where only its operator can
/// read it, such as its log. A claim needs the code.
///
/// Typed codes are compared without case, spaces or dashes
/// (`k7qm 2xpa 9trd` is `K7QM-2XPA-9TRD`), and in constant time. Its
/// `Debug` does not show the code. Use [`as_str`](SetupCode::as_str) to
/// print it on purpose. Use it with a [`Lockout`](crate::Lockout) on one
/// key, so that nobody can guess it.
///
/// ```
/// use sokkel_accounts::SetupCode;
///
/// let code = SetupCode::generate();
/// println!("Claim this installation with the setup code {}", code.as_str());
/// assert!(code.matches(&code.as_str().to_lowercase()));
/// assert!(!code.matches("guess"));
/// assert_eq!(format!("{code:?}"), "SetupCode(hidden)");
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct SetupCode(String);

impl SetupCode {
    /// The letters and digits of generated codes: no `0`, `O`, `1` or
    /// `I`, which are mistaken for each other.
    const ALPHABET: &'static [u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

    /// A code as given, trimmed. It can come from the settings.
    ///
    /// ```
    /// use sokkel_accounts::SetupCode;
    ///
    /// assert_eq!(SetupCode::new(" K7QM-2XPA-9TRD ").as_str(), "K7QM-2XPA-9TRD");
    /// ```
    pub fn new(code: &str) -> SetupCode {
        SetupCode(code.trim().to_owned())
    }

    /// A random code of three groups of four, such as `K7QM-2XPA-9TRD`. It
    /// has 60 bits from the operating system's randomness, through a
    /// cryptographic generator.
    ///
    /// ```
    /// use sokkel_accounts::SetupCode;
    ///
    /// let code = SetupCode::generate();
    /// assert_eq!(code.as_str().len(), 14);
    /// assert_eq!(code.as_str().split('-').count(), 3);
    /// ```
    pub fn generate() -> SetupCode {
        let mut rng = rand::rng();
        let groups: Vec<String> = (0..3)
            .map(|_| {
                (0..4)
                    .map(|_| {
                        char::from(
                            SetupCode::ALPHABET[rng.random_range(0..SetupCode::ALPHABET.len())],
                        )
                    })
                    .collect()
            })
            .collect();
        SetupCode(groups.join("-"))
    }

    /// The code as given or made, to print for the operator.
    ///
    /// ```
    /// use sokkel_accounts::SetupCode;
    ///
    /// assert_eq!(SetupCode::new("abc").as_str(), "abc");
    /// ```
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `typed` is this code. It ignores case and everything but
    /// letters and digits. The comparison is in constant time. Thus the
    /// time of the answer does not tell how much of a guess was right.
    ///
    /// ```
    /// use sokkel_accounts::SetupCode;
    ///
    /// let code = SetupCode::new("K7QM-2XPA-9TRD");
    /// assert!(code.matches("k7qm 2xpa 9trd"));
    /// assert!(code.matches("K7QM2XPA9TRD"));
    /// assert!(!code.matches("K7QM-2XPA-9TRE"));
    /// assert!(!code.matches(""));
    /// ```
    pub fn matches(&self, typed: &str) -> bool {
        let given = comparable(typed);
        let wanted = comparable(&self.0);
        !wanted.is_empty() && bool::from(given.as_bytes().ct_eq(wanted.as_bytes()))
    }

    /// The code as it is compared: upper case, letters and digits only.
    /// Keep the hash of this (a [`TokenHash`](crate::TokenHash)) to find a
    /// typed code among many, such as one-time codes that pair a device.
    /// You then do not keep the codes themselves.
    ///
    /// ```
    /// use sokkel_accounts::{SetupCode, TokenHash};
    ///
    /// let code = SetupCode::new("K7QM-2XPA-9TRD");
    /// assert_eq!(code.key(), "K7QM2XPA9TRD");
    /// let typed = SetupCode::new("k7qm 2xpa 9trd");
    /// assert_eq!(TokenHash::of(&typed.key()), TokenHash::of(&code.key()));
    /// ```
    pub fn key(&self) -> String {
        comparable(&self.0)
    }
}

impl fmt::Debug for SetupCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SetupCode(hidden)")
    }
}

/// A code made comparable: upper case, letters and digits only.
fn comparable(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setup_code_matches_without_case_spaces_or_dashes() {
        let code = SetupCode::new("K7QM-2XPA-9TRD");
        assert!(code.matches("k7qm 2xpa 9trd"));
        assert!(code.matches("K7QM2XPA9TRD"));
        assert!(!code.matches("K7QM-2XPA-9TRE"));
        assert!(!code.matches(""));
        assert_eq!(format!("{code:?}"), "SetupCode(hidden)");
    }

    #[test]
    fn an_empty_code_matches_nothing() {
        assert!(!SetupCode::new(" - ").matches(""));
    }

    #[test]
    fn generated_codes_use_the_alphabet() {
        let code = SetupCode::generate();
        for group in code.as_str().split('-') {
            assert_eq!(group.len(), 4);
            assert!(group.bytes().all(|b| SetupCode::ALPHABET.contains(&b)));
        }
        assert_ne!(SetupCode::generate(), code);
    }
}
