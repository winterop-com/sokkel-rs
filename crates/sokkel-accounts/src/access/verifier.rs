//! Verifying access tokens: any service that holds the public keys.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

use super::claims::Wire;
use super::{ALGORITHM, Claims, Header, KeyId, MAX_TOKEN_BYTES, PublicKey};
use crate::{Email, Role, RoleSet};

/// Why a [`Verifier`] refused a token: which check failed.
///
/// The checks run in the order of the variants, and the claims are read
/// only once the signature holds, so a forged token is
/// [`Signature`](VerifyError::Signature) whatever it claims. With the
/// `axum` feature each is `401`: `token_expired` for
/// [`Expired`](VerifyError::Expired), so a client knows to get a new
/// token, and `unauthorized` for the rest.
///
/// ```
/// use sokkel_accounts::access::VerifyError;
///
/// assert_eq!(VerifyError::Expired.to_string(), "The access token has expired.");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum VerifyError {
    /// Longer than [`MAX_TOKEN_BYTES`]: not read at all.
    #[error("The access token is too long.")]
    TooLong,
    /// Not a compact JWS of this crate's form: not three base64url parts,
    /// a header or claims that do not read, no key id, a `typ` other than
    /// `at+jwt`, or a `crit` header.
    #[error("That is not an access token.")]
    Malformed,
    /// Signed with an algorithm other than EdDSA (`none` and `HS256`
    /// included), named here.
    #[error("The access token's algorithm {0:?} is not accepted.")]
    Algorithm(String),
    /// Signed with a key the verifier does not hold (named here): one
    /// retired, or another issuer's.
    #[error("The access token was signed with an unknown key {0:?}.")]
    UnknownKey(String),
    /// The signature is not the key's over the token: a token altered, or
    /// forged.
    #[error("The access token's signature does not verify.")]
    Signature,
    /// Issued by another issuer than the verifier's.
    #[error("The access token is from another issuer.")]
    Issuer,
    /// For another service than the verifier's.
    #[error("The access token is for another service.")]
    Audience,
    /// Past its expiry (and the leeway).
    #[error("The access token has expired.")]
    Expired,
    /// Not good yet: issued in the future (beyond the leeway), by a clock
    /// ahead of this one.
    #[error("The access token is not good yet.")]
    NotYetValid,
}

/// Checks access tokens: the public keys it trusts, by key id; the issuer
/// it expects (`iss`); its own service's name (`aud`); and how far clocks
/// may disagree (the leeway, 30 seconds by default).
///
/// [`verify`](Verifier::verify) needs no storage and no call to the
/// issuing service: a service with its own database knows who is signed in
/// from the token alone. It checks, in order: the token's length, its
/// form, that it is signed with EdDSA, the signature with the key the
/// header's `kid` names, the issuer, the audience, and expiry and
/// not-before (with the leeway). It answers the token's [`Claims`], or a
/// [`VerifyError`] naming the check that failed.
///
/// **Rotating keys:** a verifier holds several keys, so a key is replaced
/// without refusing a token: add the new public key to every verifier,
/// then switch the issuer to the new signing key, then, once the last
/// token signed with the old key has expired (the issuer's longest
/// lifetime, at most an hour), remove the old public key.
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Access { Member }
/// # impl sokkel_accounts::Role for Access {
/// #     const ALL: &'static [Access] = &[Access::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// use sokkel_accounts::access::{Issuer, KeyError, PUBLIC_KEYS_VAR, PublicKey, SigningKey, Subject, Verifier, VerifyError};
/// use sokkel_accounts::{AccountId, Email};
///
/// /// At start-up: the public keys from the environment.
/// fn verifier() -> Result<Verifier, KeyError> {
///     let keys = PublicKey::list_from_env(PUBLIC_KEYS_VAR)?;
///     Ok(Verifier::new("https://accounts.example.org", "orders-eu").with_keys(keys))
/// }
///
/// let (old, new) = (SigningKey::generate(), SigningKey::generate());
/// let verifier = Verifier::new("https://accounts.example.org", "orders-eu")
///     .with_keys([old.public_key(), new.public_key()]);
///
/// let ada = Subject::<Access>::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?);
/// for key in [old, new] {
///     let issuer = Issuer::new(key, "https://accounts.example.org", ["orders-eu", "orders-us"]);
///     let token = issuer.issue(&ada, "orders-eu", 5)?;
///     assert_eq!(verifier.verify::<Access>(token.as_str())?.account, ada.account);
///
///     let elsewhere = issuer.issue(&ada, "orders-us", 5)?;
///     assert_eq!(verifier.verify::<Access>(elsewhere.as_str()), Err(VerifyError::Audience));
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone)]
pub struct Verifier {
    keys: BTreeMap<KeyId, PublicKey>,
    issuer: String,
    audience: String,
    leeway: Duration,
}

impl Verifier {
    /// How far apart the issuer's clock and this one may be by default.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::access::Verifier::DEFAULT_LEEWAY.as_secs(), 30);
    /// ```
    pub const DEFAULT_LEEWAY: Duration = Duration::from_secs(30);

    /// A verifier accepting tokens from `issuer` for `audience` (this
    /// service), with no keys yet: add them with
    /// [`with_key`](Verifier::with_key) or [`with_keys`](Verifier::with_keys).
    ///
    /// ```
    /// use sokkel_accounts::access::Verifier;
    ///
    /// let verifier = Verifier::new("https://accounts.example.org", "orders");
    /// assert_eq!((verifier.issuer(), verifier.audience()), ("https://accounts.example.org", "orders"));
    /// ```
    pub fn new(issuer: impl Into<String>, audience: impl Into<String>) -> Verifier {
        Verifier {
            keys: BTreeMap::new(),
            issuer: issuer.into(),
            audience: audience.into(),
            leeway: Verifier::DEFAULT_LEEWAY,
        }
    }

    /// The same, trusting `key` as well.
    ///
    /// ```
    /// use sokkel_accounts::access::{SigningKey, Verifier};
    ///
    /// let key = SigningKey::generate();
    /// let verifier = Verifier::new("accounts", "orders").with_key(key.public_key());
    /// assert!(verifier.trusts(key.key_id()));
    /// ```
    #[must_use]
    pub fn with_key(mut self, key: PublicKey) -> Verifier {
        self.keys.insert(key.key_id().clone(), key);
        self
    }

    /// The same, trusting these keys as well.
    ///
    /// ```
    /// use sokkel_accounts::access::{SigningKey, Verifier};
    ///
    /// let (a, b) = (SigningKey::generate(), SigningKey::generate());
    /// let verifier = Verifier::new("accounts", "orders").with_keys([a.public_key(), b.public_key()]);
    /// assert_eq!(verifier.key_ids().count(), 2);
    /// ```
    #[must_use]
    pub fn with_keys(self, keys: impl IntoIterator<Item = PublicKey>) -> Verifier {
        keys.into_iter().fold(self, Verifier::with_key)
    }

    /// The same, no longer trusting the key with this id (the last step
    /// of a rotation).
    ///
    /// ```
    /// use sokkel_accounts::access::{SigningKey, Verifier};
    ///
    /// let old = SigningKey::generate();
    /// let verifier = Verifier::new("accounts", "orders").with_key(old.public_key()).without_key(old.key_id());
    /// assert!(!verifier.trusts(old.key_id()));
    /// ```
    #[must_use]
    pub fn without_key(mut self, id: &KeyId) -> Verifier {
        self.keys.remove(id);
        self
    }

    /// The same, letting clocks disagree by `leeway` when checking expiry
    /// and not-before. Keep it to seconds.
    ///
    /// ```
    /// use std::time::Duration;
    /// use sokkel_accounts::access::Verifier;
    ///
    /// let verifier = Verifier::new("accounts", "orders").with_leeway(Duration::from_secs(5));
    /// assert_eq!(verifier.leeway(), Duration::from_secs(5));
    /// ```
    #[must_use]
    pub fn with_leeway(mut self, leeway: Duration) -> Verifier {
        self.leeway = leeway;
        self
    }

    /// The issuer it expects (`iss`).
    ///
    /// ```
    /// use sokkel_accounts::access::Verifier;
    ///
    /// assert_eq!(Verifier::new("accounts", "orders").issuer(), "accounts");
    /// ```
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// The audience it is (`aud`).
    ///
    /// ```
    /// use sokkel_accounts::access::Verifier;
    ///
    /// assert_eq!(Verifier::new("accounts", "orders").audience(), "orders");
    /// ```
    pub fn audience(&self) -> &str {
        &self.audience
    }

    /// How far clocks may disagree.
    ///
    /// ```
    /// use sokkel_accounts::access::Verifier;
    ///
    /// assert_eq!(Verifier::new("accounts", "orders").leeway(), Verifier::DEFAULT_LEEWAY);
    /// ```
    pub fn leeway(&self) -> Duration {
        self.leeway
    }

    /// Whether it trusts the key with this id.
    ///
    /// ```
    /// use sokkel_accounts::access::{SigningKey, Verifier};
    ///
    /// assert!(!Verifier::new("accounts", "orders").trusts(SigningKey::generate().key_id()));
    /// ```
    pub fn trusts(&self, id: &KeyId) -> bool {
        self.keys.contains_key(id)
    }

    /// The ids of the keys it trusts, in order.
    ///
    /// ```
    /// use sokkel_accounts::access::Verifier;
    ///
    /// assert_eq!(Verifier::new("accounts", "orders").key_ids().count(), 0);
    /// ```
    pub fn key_ids(&self) -> impl Iterator<Item = &KeyId> {
        self.keys.keys()
    }

    /// The claims of `token`, if it passes every check; otherwise the
    /// check it failed. `R` is the application's role type.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::access::{SigningKey, Verifier, VerifyError};
    ///
    /// let verifier = Verifier::new("accounts", "orders").with_key(SigningKey::generate().public_key());
    /// assert_eq!(verifier.verify::<Access>("not a token"), Err(VerifyError::Malformed));
    /// ```
    pub fn verify<R: Role>(&self, token: &str) -> Result<Claims<R>, VerifyError> {
        self.verify_at(token, Utc::now())
    }

    /// [`verify`](Verifier::verify) as if it were `now`.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use chrono::{TimeDelta, Utc};
    /// use sokkel_accounts::access::{Issuer, SigningKey, Subject, Verifier, VerifyError};
    /// use sokkel_accounts::{AccountId, Email};
    ///
    /// let key = SigningKey::generate();
    /// let verifier = Verifier::new("accounts", "orders").with_key(key.public_key());
    /// let issuer = Issuer::new(key, "accounts", ["orders"]);
    /// let ada = Subject::<Access>::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?);
    /// let token = issuer.issue(&ada, "orders", 5)?;
    ///
    /// let later = Utc::now() + TimeDelta::minutes(6);
    /// assert_eq!(verifier.verify_at::<Access>(token.as_str(), later), Err(VerifyError::Expired));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn verify_at<R: Role>(
        &self,
        token: &str,
        now: DateTime<Utc>,
    ) -> Result<Claims<R>, VerifyError> {
        if token.len() > MAX_TOKEN_BYTES {
            return Err(VerifyError::TooLong);
        }
        let mut parts = token.split('.');
        let (Some(header), Some(payload), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(VerifyError::Malformed);
        };

        let header: Header = decode_json(header)?;
        if header.alg != ALGORITHM {
            return Err(VerifyError::Algorithm(header.alg));
        }
        if header.crit.is_some() || !header.typ.as_deref().is_some_and(super::is_access_type) {
            return Err(VerifyError::Malformed);
        }
        let kid = header.kid.ok_or(VerifyError::Malformed)?;
        let key = self
            .keys
            .iter()
            .find(|(id, _)| id.as_str() == kid)
            .map(|(_, key)| key)
            .ok_or(VerifyError::UnknownKey(kid))?;

        let signature: [u8; 64] = decode(signature)?
            .try_into()
            .map_err(|_| VerifyError::Signature)?;
        let signed = &token[..header_and_payload_len(token)];
        if !key.verifies(signed.as_bytes(), &signature) {
            return Err(VerifyError::Signature);
        }

        let claims: Wire = decode_json(payload)?;
        if claims.iss != self.issuer {
            return Err(VerifyError::Issuer);
        }
        if !claims.aud.names(&self.audience) {
            return Err(VerifyError::Audience);
        }
        let leeway = TimeDelta::from_std(self.leeway).unwrap_or(TimeDelta::zero());
        let issued_at = time(claims.iat)?;
        let expires_at = time(claims.exp)?;
        let not_before = claims.nbf.map(time).transpose()?.unwrap_or(issued_at);
        if now - leeway >= expires_at {
            return Err(VerifyError::Expired);
        }
        if now + leeway < not_before.max(issued_at) {
            return Err(VerifyError::NotYetValid);
        }

        Ok(Claims {
            account: claims.sub,
            email: Email::parse(&claims.email).map_err(|_| VerifyError::Malformed)?,
            name: claims.name,
            phone: claims.phone,
            roles: RoleSet::new(claims.roles.iter().filter_map(|name| R::from_name(name))),
            issuer: claims.iss,
            audience: self.audience.clone(),
            issued_at,
            expires_at,
            key_id: key.key_id().clone(),
        })
    }
}

impl fmt::Debug for Verifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Verifier")
            .field("issuer", &self.issuer)
            .field("audience", &self.audience)
            .field("keys", &self.keys.keys().collect::<Vec<_>>())
            .field("leeway", &self.leeway)
            .finish()
    }
}

/// The length of `header.payload`, the part the signature covers.
fn header_and_payload_len(token: &str) -> usize {
    token.rfind('.').unwrap_or(0)
}

/// A base64url part, without padding, canonical.
fn decode(part: &str) -> Result<Vec<u8>, VerifyError> {
    URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| VerifyError::Malformed)
}

/// A base64url part holding a JSON object.
fn decode_json<T: serde::de::DeserializeOwned>(part: &str) -> Result<T, VerifyError> {
    serde_json::from_slice(&decode(part)?).map_err(|_| VerifyError::Malformed)
}

/// A NumericDate (seconds since 1970).
fn time(seconds: i64) -> Result<DateTime<Utc>, VerifyError> {
    DateTime::from_timestamp(seconds, 0).ok_or(VerifyError::Malformed)
}
