//! Issuing access tokens: the service that keeps the accounts signs them.

use std::collections::BTreeSet;
use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, TimeDelta, Utc};
use thiserror::Error;

use super::claims::{Audience, Wire};
use super::{ALGORITHM, Header, KeyId, MAX_TOKEN_BYTES, PublicKey, SigningKey, Subject, TYPE};
use crate::Role;

/// Why an [`Issuer`] did not issue a token.
///
/// ```
/// use sokkel_accounts::access::IssueError;
///
/// let refusal = IssueError::UnknownAudience("billing".into());
/// assert_eq!(refusal.to_string(), "No access tokens are issued for \"billing\".");
/// ```
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum IssueError {
    /// The audience is not one the issuer issues for (400
    /// `unknown_audience` with the `axum` feature).
    #[error("No access tokens are issued for {0:?}.")]
    UnknownAudience(String),
    /// The lifetime asked for is zero, or longer than
    /// [`Issuer::MAX_MINUTES`] (400 `bad_lifetime`).
    #[error("An access token lasts from 1 to {max} minutes, not {0}.", max = Issuer::MAX_MINUTES)]
    Lifetime(u32),
    /// The token would be longer than a verifier accepts
    /// ([`MAX_TOKEN_BYTES`]). A name or a list of roles is far too long.
    #[error("The access token would be longer than {MAX_TOKEN_BYTES} bytes.")]
    TooLong,
    /// The claims did not encode. This is not expected to occur.
    #[error("the access token's claims did not encode: {0}")]
    Encoding(#[from] serde_json::Error),
}

/// A signed access token, as issued: the text to send as
/// `Authorization: Bearer <token>`, and when it expires.
///
/// Its `Debug` does not show it, and it has no `Display`. Thus it does not
/// get into a log by accident.
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Access { Member }
/// # impl sokkel_accounts::Role for Access {
/// #     const ALL: &'static [Access] = &[Access::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// use sokkel_accounts::access::{Issuer, SigningKey, Subject};
/// use sokkel_accounts::{AccountId, Email};
///
/// let issuer = Issuer::new(SigningKey::generate(), "accounts", ["orders"]);
/// let ada = Subject::<Access>::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?);
/// let token = issuer.issue(&ada, "orders", 5)?;
/// assert_eq!(token.as_str().split('.').count(), 3);
/// assert_eq!(format!("{token:?}"), "AccessToken(hidden)");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken {
    text: String,
    expires_at: DateTime<Utc>,
}

impl AccessToken {
    /// The token as text.
    ///
    /// ```
    /// # fn f(token: sokkel_accounts::access::AccessToken) {
    /// let header = format!("Bearer {}", token.as_str());
    /// # }
    /// ```
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The token as owned text.
    ///
    /// ```
    /// # fn f(token: sokkel_accounts::access::AccessToken) {
    /// let text: String = token.into_string();
    /// # }
    /// ```
    pub fn into_string(self) -> String {
        self.text
    }

    /// When it expires.
    ///
    /// ```
    /// # fn f(token: sokkel_accounts::access::AccessToken) {
    /// assert!(token.expires_at() > chrono::Utc::now());
    /// # }
    /// ```
    pub fn expires_at(&self) -> DateTime<Utc> {
        self.expires_at
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(hidden)")
    }
}

/// Issues access tokens. It has the signing key and its id, the issuer's
/// name (`iss`), and the audiences that it issues for.
///
/// It is in the one service that keeps the accounts. It turns a signed-in
/// session (or an account that it looked up) into a token for one
/// audience. The audience is a service that checks the token with a
/// [`Verifier`] that holds the public key. An audience that is not on the
/// list is refused. Thus a session cannot buy a token for a service that
/// the issuer does not know.
///
/// A token lasts as many minutes as the caller asks. If a request names no
/// lifetime, the exchange handler gives
/// [`DEFAULT_MINUTES`](Issuer::DEFAULT_MINUTES) (5). The issuer gives at
/// most [`MAX_MINUTES`](Issuer::MAX_MINUTES) (60).
///
/// Sign-out ends a session at once, but a token that is already issued is
/// good until it expires. Keep lifetimes to a few minutes. Make clients
/// ask for a new token when one expires.
///
/// [`Verifier`]: super::Verifier
///
/// ```
/// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// # enum Access { Member }
/// # impl sokkel_accounts::Role for Access {
/// #     const ALL: &'static [Access] = &[Access::Member];
/// #     fn name(self) -> &'static str { "member" }
/// # }
/// use sokkel_accounts::access::{IssueError, Issuer, KeyError, SIGNING_KEY_VAR, SigningKey, Subject};
/// use sokkel_accounts::{AccountId, Email};
///
/// /// At start-up: the key from the environment (or a secret store).
/// fn issuer() -> Result<Issuer, KeyError> {
///     let key = SigningKey::from_env(SIGNING_KEY_VAR)?;
///     Ok(Issuer::new(key, "https://accounts.example.org", ["orders-eu", "orders-us"]))
/// }
/// # let issuer = Issuer::new(SigningKey::generate(), "https://accounts.example.org", ["orders-eu", "orders-us"]);
///
/// let ada = Subject::<Access>::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?);
/// assert!(issuer.issue(&ada, "orders-eu", Issuer::DEFAULT_MINUTES).is_ok());
/// assert!(matches!(issuer.issue(&ada, "billing", 5), Err(IssueError::UnknownAudience(_))));
/// assert!(matches!(issuer.issue(&ada, "orders-eu", 24 * 60), Err(IssueError::Lifetime(_))));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone)]
pub struct Issuer {
    key: SigningKey,
    issuer: String,
    audiences: BTreeSet<String>,
}

impl Issuer {
    /// How many minutes a token lasts when the exchange request names no
    /// lifetime.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::access::Issuer::DEFAULT_MINUTES, 5);
    /// ```
    pub const DEFAULT_MINUTES: u32 = 5;

    /// The most minutes a token may last.
    ///
    /// ```
    /// assert_eq!(sokkel_accounts::access::Issuer::MAX_MINUTES, 60);
    /// ```
    pub const MAX_MINUTES: u32 = 60;

    /// An issuer that signs with `key` and issues for these audiences
    /// only. Its name is `issuer` (`iss`: the name that verifiers expect,
    /// often the URL of the service).
    ///
    /// ```
    /// use sokkel_accounts::access::{Issuer, SigningKey};
    ///
    /// let issuer = Issuer::new(SigningKey::generate(), "accounts", ["orders", "billing"]);
    /// assert!(issuer.issues_for("billing"));
    /// assert!(!issuer.issues_for("reports"));
    /// ```
    pub fn new<A: Into<String>>(
        key: SigningKey,
        issuer: impl Into<String>,
        audiences: impl IntoIterator<Item = A>,
    ) -> Issuer {
        Issuer {
            key,
            issuer: issuer.into(),
            audiences: audiences.into_iter().map(Into::into).collect(),
        }
    }

    /// The issuer's name (`iss`).
    ///
    /// ```
    /// use sokkel_accounts::access::{Issuer, SigningKey};
    ///
    /// let issuer = Issuer::new(SigningKey::generate(), "accounts", ["orders"]);
    /// assert_eq!(issuer.issuer(), "accounts");
    /// ```
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// Whether it issues tokens for `audience`.
    ///
    /// ```
    /// use sokkel_accounts::access::{Issuer, SigningKey};
    ///
    /// let issuer = Issuer::new(SigningKey::generate(), "accounts", ["orders"]);
    /// assert!(issuer.issues_for("orders"));
    /// ```
    pub fn issues_for(&self, audience: &str) -> bool {
        self.audiences.contains(audience)
    }

    /// The audiences it issues for, in order.
    ///
    /// ```
    /// use sokkel_accounts::access::{Issuer, SigningKey};
    ///
    /// let issuer = Issuer::new(SigningKey::generate(), "accounts", ["orders", "billing"]);
    /// assert_eq!(issuer.audiences().collect::<Vec<_>>(), ["billing", "orders"]);
    /// ```
    pub fn audiences(&self) -> impl Iterator<Item = &str> {
        self.audiences.iter().map(String::as_str)
    }

    /// The id of the key it signs with, which each token's header names.
    ///
    /// ```
    /// use sokkel_accounts::access::{Issuer, SigningKey};
    ///
    /// let key = SigningKey::generate();
    /// let id = key.key_id().clone();
    /// assert_eq!(Issuer::new(key, "accounts", ["orders"]).key_id(), &id);
    /// ```
    pub fn key_id(&self) -> &KeyId {
        self.key.key_id()
    }

    /// The public key the verifiers need.
    ///
    /// ```
    /// use sokkel_accounts::access::{Issuer, SigningKey};
    ///
    /// let issuer = Issuer::new(SigningKey::generate(), "accounts", ["orders"]);
    /// println!("public key {} (kid {})", issuer.public_key(), issuer.key_id());
    /// ```
    pub fn public_key(&self) -> PublicKey {
        self.key.public_key()
    }

    /// A token about `subject` for `audience`, good for `minutes` from now
    /// (1 to [`MAX_MINUTES`](Issuer::MAX_MINUTES)).
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use sokkel_accounts::access::{Issuer, SigningKey, Subject};
    /// use sokkel_accounts::{AccountId, Email};
    ///
    /// let issuer = Issuer::new(SigningKey::generate(), "accounts", ["orders"]);
    /// let ada = Subject::<Access>::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?);
    /// let token = issuer.issue(&ada, "orders", 10)?;
    /// assert!(token.expires_at() <= chrono::Utc::now() + chrono::TimeDelta::minutes(10));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn issue<R: Role>(
        &self,
        subject: &Subject<R>,
        audience: &str,
        minutes: u32,
    ) -> Result<AccessToken, IssueError> {
        self.issue_at(subject, audience, minutes, Utc::now())
    }

    /// [`issue`](Issuer::issue) as if it were `now`.
    ///
    /// ```
    /// # #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    /// # enum Access { Member }
    /// # impl sokkel_accounts::Role for Access {
    /// #     const ALL: &'static [Access] = &[Access::Member];
    /// #     fn name(self) -> &'static str { "member" }
    /// # }
    /// use chrono::{DateTime, TimeDelta};
    /// use sokkel_accounts::access::{Issuer, SigningKey, Subject};
    /// use sokkel_accounts::{AccountId, Email};
    ///
    /// let issuer = Issuer::new(SigningKey::generate(), "accounts", ["orders"]);
    /// let ada = Subject::<Access>::new(AccountId::new(uuid::Uuid::nil()), Email::parse("ada@example.org")?);
    /// let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    /// let token = issuer.issue_at(&ada, "orders", 5, now)?;
    /// assert_eq!(token.expires_at(), now + TimeDelta::minutes(5));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn issue_at<R: Role>(
        &self,
        subject: &Subject<R>,
        audience: &str,
        minutes: u32,
        now: DateTime<Utc>,
    ) -> Result<AccessToken, IssueError> {
        if !self.issues_for(audience) {
            return Err(IssueError::UnknownAudience(audience.to_owned()));
        }
        if minutes == 0 || minutes > Issuer::MAX_MINUTES {
            return Err(IssueError::Lifetime(minutes));
        }
        let issued_at = now.timestamp();
        let expires_at = issued_at + i64::from(minutes) * 60;
        let claims = Wire {
            iss: self.issuer.clone(),
            sub: subject.account,
            aud: Audience::One(audience.to_owned()),
            iat: issued_at,
            nbf: Some(issued_at),
            exp: expires_at,
            email: subject.email.as_str().to_owned(),
            name: subject.name.clone(),
            phone: subject.phone.clone(),
            roles: subject
                .roles
                .names()
                .into_iter()
                .map(String::from)
                .collect(),
        };
        let header = Header {
            alg: ALGORITHM.to_owned(),
            typ: Some(TYPE.to_owned()),
            kid: Some(self.key.key_id().as_str().to_owned()),
            crit: None,
        };
        let mut text = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header)?),
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?)
        );
        let signature = self.key.sign(text.as_bytes());
        text.push('.');
        text.push_str(&URL_SAFE_NO_PAD.encode(signature));
        if text.len() > MAX_TOKEN_BYTES {
            return Err(IssueError::TooLong);
        }
        Ok(AccessToken {
            text,
            expires_at: DateTime::from_timestamp(expires_at, 0)
                .unwrap_or(now + TimeDelta::minutes(i64::from(minutes))),
        })
    }
}

impl fmt::Debug for Issuer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Issuer")
            .field("issuer", &self.issuer)
            .field("key", &self.key)
            .field("audiences", &self.audiences)
            .finish()
    }
}
