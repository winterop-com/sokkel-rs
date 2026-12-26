//! Short-lived signed access tokens (the `access-tokens` feature). One
//! service keeps the accounts and issues the tokens. Other services check
//! them without storage.
//!
//! Some applications have a central service (accounts, sign-in, sessions)
//! and several services with databases of their own. These services must
//! know who is signed in, but not ask the central service on every
//! request. The central service's [`Issuer`] turns a signed-in session
//! into an access token for one service (an audience). The token is good
//! for a few minutes. That service's [`Verifier`] checks it with only the
//! issuer's public key. It gets the token's [`Claims`]: the account, its
//! email, its name, its phone number and its roles.
//!
//! See the [crate guide](crate#access-tokens) for the whole flow, with
//! axum.
//!
//! # The token
//!
//! The token is a compact JWS (RFC 7515) signed with Ed25519 (`EdDSA`, RFC
//! 8037). It has three base64url parts, `header.claims.signature`.
//!
//! - **Header:** `{"alg":"EdDSA","typ":"at+jwt","kid":"<key id>"}`. The
//!   [`KeyId`] is the key's RFC 7638 thumbprint.
//! - **Claims:**
//!   - `iss`: the issuer
//!   - `sub`: the account's id
//!   - `aud`: the service that the token is for
//!   - `iat` and `nbf`: when it was issued
//!   - `exp`: when it expires
//!   - `email`
//!   - `name` and `phone_number`, if the account has them (`phone_number`
//!     is the OpenID Connect claim)
//!   - `roles`: role names, if any
//!
//! A verifier accepts `EdDSA` and nothing else. It refuses `none`, `HS256`
//! and every other algorithm before it uses any key. Thus no token can
//! choose how it is checked.
//!
//! # Keys
//!
//! The issuer's [`SigningKey`] is base64url text. It comes from the
//! environment (by convention [`SIGNING_KEY_VAR`],
//! `ACCESS_TOKEN_SIGNING_KEY`) or a secret store, never from a file in a
//! repository. The verifiers' [`PublicKey`]s are not secret. They are a
//! list in [`PUBLIC_KEYS_VAR`] (`ACCESS_TOKEN_PUBLIC_KEYS`) or in
//! settings. Make a key once with [`SigningKey::generate`], or with this
//! command:
//!
//! ```sh
//! cargo run -p sokkel-accounts --example access_keys --features access-tokens
//! ```
//!
//! The command prints a new private key (for the secret store) with its
//! public key and key id (for the verifiers). If
//! `ACCESS_TOKEN_SIGNING_KEY` is set, it prints the public key and id of
//! that key instead.
//!
//! ```
//! use sokkel_accounts::access::{PublicKey, SigningKey};
//!
//! let key = SigningKey::generate();
//! let secret = key.reveal_base64(); // to the secret store
//! let public = key.public_key().to_string(); // to the verifiers
//! assert_eq!(PublicKey::from_base64(&public)?.key_id(), key.key_id());
//! # Ok::<(), sokkel_accounts::access::KeyError>(())
//! ```
//!
//! # Lifetimes and signing out
//!
//! A token lasts as long as the caller asks: 1 to [`Issuer::MAX_MINUTES`]
//! (60) minutes. If the caller asks for no lifetime, the exchange gives
//! [`Issuer::DEFAULT_MINUTES`] (5).
//!
//! Sign-out ends the session at once, but **a token that is already issued
//! is good until it expires**. Nothing recalls it, because no service asks
//! the central one about it. Keep lifetimes to a few minutes. Then a
//! signed-out client (or an account whose roles were taken) loses access
//! within them. Make clients ask for a new token when theirs expires (a
//! `401 token_expired`).
//!
//! # Rotating the key
//!
//! A [`Verifier`] holds several public keys, by key id. Thus you can
//! replace the signing key, and no good token is refused:
//!
//! 1. Make a new key, and add its public key to every verifier (beside the
//!    old one).
//! 2. Switch the issuer to the new signing key.
//! 3. Wait until the last token signed with the old key has expired (the
//!    longest lifetime issued, at most an hour). Then remove the old
//!    public key.
//!
//! If a verifier does not hold the key that signed a token, it refuses the
//! token as [`VerifyError::UnknownKey`].

mod claims;
mod issuer;
mod keys;
mod verifier;

pub use claims::{Claims, Subject};
pub use issuer::{AccessToken, IssueError, Issuer};
pub use keys::{KeyError, KeyId, PUBLIC_KEYS_VAR, PublicKey, SIGNING_KEY_VAR, SigningKey};
pub use verifier::{Verifier, VerifyError};

use serde::{Deserialize, Serialize};

/// The longest token that a verifier reads, in bytes. An issuer refuses to
/// make a longer one. A token is a few hundred bytes. The limit leaves
/// room for a long name and many roles, and keeps a request header small.
///
/// ```
/// assert_eq!(sokkel_accounts::access::MAX_TOKEN_BYTES, 4096);
/// ```
pub const MAX_TOKEN_BYTES: usize = 4096;

/// The one algorithm signed and accepted: Ed25519.
const ALGORITHM: &str = "EdDSA";

/// The header's `typ`: an access token, as RFC 9068 names it.
const TYPE: &str = "at+jwt";

/// Whether a header's `typ` says an access token (RFC 9068 allows the
/// media type's full name too).
fn is_access_type(typ: &str) -> bool {
    typ.eq_ignore_ascii_case(TYPE) || typ.eq_ignore_ascii_case("application/at+jwt")
}

/// A JWS's protected header.
#[derive(Debug, Serialize, Deserialize)]
struct Header {
    alg: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    typ: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kid: Option<String>,
    /// Extensions the token says must be understood: this crate
    /// understands none, so a token with any is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    crit: Option<serde_json::Value>,
}

/// Whether `token` has the shape of a compact JWS (three parts, two dots),
/// as an access token has and a session token never does.
#[cfg(feature = "axum")]
pub(crate) fn looks_like_jws(token: &str) -> bool {
    token.bytes().filter(|&b| b == b'.').count() == 2
}
