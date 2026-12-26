//! Ed25519 keys for access tokens, as text, and their ids.

use std::fmt;

use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use rand::Rng;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// The environment variable that [`SigningKey::from_env`] usually gets. It
/// holds the issuer's private key, as base64url text.
///
/// ```
/// assert_eq!(sokkel_accounts::access::SIGNING_KEY_VAR, "ACCESS_TOKEN_SIGNING_KEY");
/// ```
pub const SIGNING_KEY_VAR: &str = "ACCESS_TOKEN_SIGNING_KEY";

/// The environment variable that [`PublicKey::list_from_env`] usually
/// gets. It holds the public keys that a verifier accepts, as base64url
/// text, separated by commas or white space.
///
/// ```
/// assert_eq!(sokkel_accounts::access::PUBLIC_KEYS_VAR, "ACCESS_TOKEN_PUBLIC_KEYS");
/// ```
pub const PUBLIC_KEYS_VAR: &str = "ACCESS_TOKEN_PUBLIC_KEYS";

/// Keys as text: base64url, with or without padding.
const KEY_TEXT: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Why a key cannot be read.
///
/// ```
/// use sokkel_accounts::access::{KeyError, SigningKey};
///
/// assert_eq!(SigningKey::from_base64("not base64!"), Err(KeyError::NotBase64));
/// assert_eq!(SigningKey::from_base64("AAAA"), Err(KeyError::Length(3)));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum KeyError {
    /// The environment variable is not set, or is empty.
    #[error("the environment variable {0} holds no key")]
    Missing(String),
    /// The text is not base64url.
    #[error("a key is base64url text, and this is not")]
    NotBase64,
    /// The key is not 32 bytes long. The value is its length.
    #[error("an Ed25519 key is 32 bytes, and this is {0}")]
    Length(usize),
    /// The bytes are not an Ed25519 public key, or are a weak one (of
    /// small order). Signatures under a weak key prove nothing.
    #[error("these bytes are not a usable Ed25519 public key")]
    NotAPublicKey,
}

/// The private key that an [`Issuer`](super::Issuer) signs access tokens
/// with: Ed25519, 32 bytes.
///
/// It comes from the environment or a secret store, never from a file in a
/// repository:
///
/// - [`from_env`](SigningKey::from_env) reads it from an environment
///   variable.
/// - [`from_base64`](SigningKey::from_base64) reads it from text that a
///   settings loader read.
/// - [`from_bytes`](SigningKey::from_bytes) reads it from bytes.
/// - [`generate`](SigningKey::generate) makes a new one, once, to put in
///   the secret store.
///   `cargo run -p sokkel-accounts --example access_keys --features access-tokens`
///   prints one with its public key and key id.
///
/// Its `Debug` shows only the key id, and it has no `Display`. Its bytes
/// are zeroed when it is dropped.
///
/// ```
/// use sokkel_accounts::access::SigningKey;
///
/// let key = SigningKey::generate();
/// let text = key.reveal_base64(); // into the secret store, once
/// let again = SigningKey::from_base64(&text)?;
/// assert_eq!(again.key_id(), key.key_id());
/// assert_eq!(format!("{key:?}"), format!("SigningKey({}, hidden)", key.key_id()));
/// # Ok::<(), sokkel_accounts::access::KeyError>(())
/// ```
#[derive(Clone)]
pub struct SigningKey {
    key: ed25519_dalek::SigningKey,
    id: KeyId,
}

impl SigningKey {
    /// A new key, from the operating system's randomness through a
    /// cryptographic generator (`rand::rng`). Session tokens are made the
    /// same way.
    ///
    /// ```
    /// use sokkel_accounts::access::SigningKey;
    ///
    /// assert_ne!(SigningKey::generate().key_id(), SigningKey::generate().key_id());
    /// ```
    pub fn generate() -> SigningKey {
        let mut seed = [0u8; 32];
        rand::rng().fill_bytes(&mut seed);
        let key = SigningKey::from_seed(&seed);
        seed.fill(0);
        key
    }

    /// The key whose 32 bytes are `bytes`. RFC 8032 calls these bytes the
    /// seed.
    ///
    /// ```
    /// use sokkel_accounts::access::{KeyError, SigningKey};
    ///
    /// assert!(SigningKey::from_bytes(&[7; 32]).is_ok());
    /// assert_eq!(SigningKey::from_bytes(&[7; 31]).unwrap_err(), KeyError::Length(31));
    /// ```
    pub fn from_bytes(bytes: &[u8]) -> Result<SigningKey, KeyError> {
        let seed: &[u8; 32] = bytes
            .try_into()
            .map_err(|_| KeyError::Length(bytes.len()))?;
        Ok(SigningKey::from_seed(seed))
    }

    /// The key written as base64url text, as
    /// [`reveal_base64`](SigningKey::reveal_base64) writes it. The text
    /// can have padding or not. White space around it is ignored.
    ///
    /// ```
    /// use sokkel_accounts::access::SigningKey;
    ///
    /// let key = SigningKey::from_base64(" BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc \n")?;
    /// assert_eq!(key.reveal_base64(), "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc");
    /// # Ok::<(), sokkel_accounts::access::KeyError>(())
    /// ```
    pub fn from_base64(text: &str) -> Result<SigningKey, KeyError> {
        let mut bytes = KEY_TEXT
            .decode(text.trim())
            .map_err(|_| KeyError::NotBase64)?;
        let key = SigningKey::from_bytes(&bytes);
        bytes.fill(0);
        key
    }

    /// The key in the environment variable `var` (usually
    /// [`SIGNING_KEY_VAR`]), as base64url text.
    ///
    /// ```
    /// use sokkel_accounts::access::{KeyError, SigningKey};
    ///
    /// let missing = SigningKey::from_env("SOKKEL_DOC_NO_SUCH_VARIABLE");
    /// assert_eq!(missing.unwrap_err(), KeyError::Missing("SOKKEL_DOC_NO_SUCH_VARIABLE".into()));
    /// ```
    pub fn from_env(var: &str) -> Result<SigningKey, KeyError> {
        match std::env::var(var) {
            Ok(text) if !text.trim().is_empty() => SigningKey::from_base64(&text),
            _ => Err(KeyError::Missing(var.to_owned())),
        }
    }

    /// The key as base64url text, without padding. This is the secret
    /// itself, to put in a secret store once. Never log it.
    ///
    /// ```
    /// use sokkel_accounts::access::SigningKey;
    ///
    /// assert_eq!(SigningKey::generate().reveal_base64().len(), 43);
    /// ```
    pub fn reveal_base64(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.key.as_bytes())
    }

    /// The public key, which verifiers hold.
    ///
    /// ```
    /// use sokkel_accounts::access::SigningKey;
    ///
    /// let key = SigningKey::generate();
    /// assert_eq!(key.public_key().key_id(), key.key_id());
    /// ```
    pub fn public_key(&self) -> PublicKey {
        PublicKey {
            key: self.key.verifying_key(),
            id: self.id.clone(),
        }
    }

    /// The key's id: its public key's [`KeyId`].
    ///
    /// ```
    /// use sokkel_accounts::access::SigningKey;
    ///
    /// assert_eq!(SigningKey::generate().key_id().as_str().len(), 43);
    /// ```
    pub fn key_id(&self) -> &KeyId {
        &self.id
    }

    /// Signs `message`.
    pub(crate) fn sign(&self, message: &[u8]) -> [u8; 64] {
        use ed25519_dalek::Signer as _;
        self.key.sign(message).to_bytes()
    }

    fn from_seed(seed: &[u8; 32]) -> SigningKey {
        let key = ed25519_dalek::SigningKey::from_bytes(seed);
        let id = KeyId::of(key.verifying_key().as_bytes());
        SigningKey { key, id }
    }
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SigningKey({}, hidden)", self.id)
    }
}

impl PartialEq for SigningKey {
    /// Whether it is the same key. It compares the key id, which is a hash
    /// of the public key, so no secret is compared.
    fn eq(&self, other: &SigningKey) -> bool {
        self.id == other.id
    }
}

impl Eq for SigningKey {}

/// The public half of a [`SigningKey`]: 32 bytes, written as base64url
/// text. A [`Verifier`](super::Verifier) checks signatures with it. It is
/// not a secret.
///
/// ```
/// use sokkel_accounts::access::{PublicKey, SigningKey};
///
/// let public = SigningKey::generate().public_key();
/// let text = public.to_string(); // base64url, to hand to the verifiers
/// assert_eq!(PublicKey::from_base64(&text)?, public);
/// # Ok::<(), sokkel_accounts::access::KeyError>(())
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct PublicKey {
    key: ed25519_dalek::VerifyingKey,
    id: KeyId,
}

impl PublicKey {
    /// The public key whose 32 bytes are `bytes`. It is refused if the
    /// bytes are not a point on the curve, or if the key is weak.
    ///
    /// ```
    /// use sokkel_accounts::access::{KeyError, PublicKey, SigningKey};
    ///
    /// let public = SigningKey::generate().public_key();
    /// assert_eq!(PublicKey::from_bytes(public.as_bytes())?, public);
    /// assert_eq!(PublicKey::from_bytes(&[0; 32]).unwrap_err(), KeyError::NotAPublicKey);
    /// # Ok::<(), KeyError>(())
    /// ```
    pub fn from_bytes(bytes: &[u8]) -> Result<PublicKey, KeyError> {
        let bytes: &[u8; 32] = bytes
            .try_into()
            .map_err(|_| KeyError::Length(bytes.len()))?;
        let key =
            ed25519_dalek::VerifyingKey::from_bytes(bytes).map_err(|_| KeyError::NotAPublicKey)?;
        if key.is_weak() {
            return Err(KeyError::NotAPublicKey);
        }
        Ok(PublicKey {
            key,
            id: KeyId::of(bytes),
        })
    }

    /// The public key written as base64url text. The text can have padding
    /// or not. White space around it is ignored.
    ///
    /// ```
    /// use sokkel_accounts::access::{PublicKey, SigningKey};
    ///
    /// let public = SigningKey::generate().public_key();
    /// assert_eq!(PublicKey::from_base64(&format!(" {public}\n"))?, public);
    /// # Ok::<(), sokkel_accounts::access::KeyError>(())
    /// ```
    pub fn from_base64(text: &str) -> Result<PublicKey, KeyError> {
        let bytes = KEY_TEXT
            .decode(text.trim())
            .map_err(|_| KeyError::NotBase64)?;
        PublicKey::from_bytes(&bytes)
    }

    /// Public keys written as base64url text, separated by commas or white
    /// space: the form of [`PUBLIC_KEYS_VAR`]. Empty text gives no keys.
    ///
    /// ```
    /// use sokkel_accounts::access::{PublicKey, SigningKey};
    ///
    /// let (old, new) = (SigningKey::generate().public_key(), SigningKey::generate().public_key());
    /// let keys = PublicKey::parse_list(&format!("{old}, {new}"))?;
    /// assert_eq!(keys, [old, new]);
    /// assert!(PublicKey::parse_list(" ")?.is_empty());
    /// # Ok::<(), sokkel_accounts::access::KeyError>(())
    /// ```
    pub fn parse_list(text: &str) -> Result<Vec<PublicKey>, KeyError> {
        text.split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.is_empty())
            .map(PublicKey::from_base64)
            .collect()
    }

    /// The public keys in the environment variable `var` (usually
    /// [`PUBLIC_KEYS_VAR`]), as [`parse_list`](PublicKey::parse_list)
    /// reads them. It refuses a variable that is not set or holds no key.
    ///
    /// ```
    /// use sokkel_accounts::access::{KeyError, PublicKey};
    ///
    /// let missing = PublicKey::list_from_env("SOKKEL_DOC_NO_SUCH_VARIABLE");
    /// assert_eq!(missing.unwrap_err(), KeyError::Missing("SOKKEL_DOC_NO_SUCH_VARIABLE".into()));
    /// ```
    pub fn list_from_env(var: &str) -> Result<Vec<PublicKey>, KeyError> {
        let text = std::env::var(var).unwrap_or_default();
        let keys = PublicKey::parse_list(&text)?;
        if keys.is_empty() {
            return Err(KeyError::Missing(var.to_owned()));
        }
        Ok(keys)
    }

    /// The 32 bytes.
    ///
    /// ```
    /// use sokkel_accounts::access::SigningKey;
    ///
    /// assert_eq!(SigningKey::generate().public_key().as_bytes().len(), 32);
    /// ```
    pub fn as_bytes(&self) -> &[u8; 32] {
        self.key.as_bytes()
    }

    /// The key's id, which a token's header names: see [`KeyId`].
    ///
    /// ```
    /// use sokkel_accounts::access::SigningKey;
    ///
    /// let key = SigningKey::generate();
    /// assert_eq!(key.public_key().key_id(), key.key_id());
    /// ```
    pub fn key_id(&self) -> &KeyId {
        &self.id
    }

    /// Whether `signature` is this key's over `message`, under the strict
    /// rules (no malleable signatures).
    pub(crate) fn verifies(&self, message: &[u8], signature: &[u8; 64]) -> bool {
        let signature = ed25519_dalek::Signature::from_bytes(signature);
        self.key.verify_strict(message, &signature).is_ok()
    }
}

impl fmt::Display for PublicKey {
    /// Base64url, without padding.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&URL_SAFE_NO_PAD.encode(self.key.as_bytes()))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({})", self.id)
    }
}

/// A key's id, which a token's header names (`kid`). Thus a verifier that
/// holds several keys knows which one signed the token.
///
/// It is the key's JWK thumbprint (RFC 7638): the SHA-256 of
/// `{"crv":"Ed25519","kty":"OKP","x":"<the public key>"}`, as 43 base64url
/// characters. It is made from the public key, so it cannot be set wrong.
/// A verifier that has the public key knows its id.
///
/// ```
/// use sokkel_accounts::access::SigningKey;
///
/// let key = SigningKey::from_bytes(&[7; 32])?;
/// assert_eq!(key.key_id().as_str(), key.public_key().key_id().to_string());
/// assert!(key.key_id().as_str().chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
/// # Ok::<(), sokkel_accounts::access::KeyError>(())
/// ```
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyId(String);

impl KeyId {
    /// The id as text.
    ///
    /// ```
    /// use sokkel_accounts::access::SigningKey;
    ///
    /// println!("kid {}", SigningKey::generate().key_id().as_str());
    /// ```
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The RFC 7638 thumbprint of the Ed25519 public key `public`.
    fn of(public: &[u8; 32]) -> KeyId {
        let jwk = format!(
            r#"{{"crv":"Ed25519","kty":"OKP","x":"{}"}}"#,
            URL_SAFE_NO_PAD.encode(public)
        );
        KeyId(URL_SAFE_NO_PAD.encode(Sha256::digest(jwk.as_bytes())))
    }
}

impl fmt::Display for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyId({})", self.0)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_key_id_is_the_rfc_8037_examples_thumbprint() {
        // RFC 8037, appendix A.1 and A.3: the example key and its thumbprint.
        let public = PublicKey::from_base64("11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo").unwrap();
        assert_eq!(
            public.key_id().as_str(),
            "kPrK_qmxVWaYVA9wwBF6Iuo3vVzz7TxHCTwXBygrS4k"
        );
        let private =
            SigningKey::from_base64("nWGxne_9WmC6hEr0kuwsxERJxWl7MmkZcDusAxyuf2A").unwrap();
        assert_eq!(private.public_key(), public);
    }

    #[test]
    fn a_list_reads_commas_and_white_space() {
        let a = SigningKey::from_bytes(&[1; 32]).unwrap().public_key();
        let b = SigningKey::from_bytes(&[2; 32]).unwrap().public_key();
        let keys = PublicKey::parse_list(&format!("\n{a},{b}\n {a}")).unwrap();
        assert_eq!(keys, [a.clone(), b, a]);
        assert_eq!(
            PublicKey::parse_list("abc").unwrap_err(),
            KeyError::Length(2)
        );
    }
}
