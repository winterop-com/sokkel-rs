//! Makes the Ed25519 key that signs access tokens, or shows the public half
//! of the one in use.
//!
//! ```sh
//! cargo run -p sokkel-accounts --example access_keys --features access-tokens
//! ```
//!
//! With `ACCESS_TOKEN_SIGNING_KEY` unset it makes a new key and prints
//! three lines: the private key, for the issuing service's secret store
//! (never a file in a repository, never a log), the public key, for the
//! verifying services' `ACCESS_TOKEN_PUBLIC_KEYS`, and the key id the
//! tokens' headers will name. With `ACCESS_TOKEN_SIGNING_KEY` set it reads
//! that key and prints only its public key and key id, for handing a key
//! already in use to a new verifier, or for checking which key a service
//! has:
//!
//! ```sh
//! ACCESS_TOKEN_SIGNING_KEY="<the key, from the secret store>" \
//!   cargo run -p sokkel-accounts --example access_keys --features access-tokens
//! ```
//!
//! The values go to standard output and the explanations to standard
//! error, so the output can be piped on.

use std::process::ExitCode;

use sokkel_accounts::access::{KeyError, PUBLIC_KEYS_VAR, SIGNING_KEY_VAR, SigningKey};

fn main() -> ExitCode {
    let (key, new) = match SigningKey::from_env(SIGNING_KEY_VAR) {
        Ok(key) => (key, false),
        Err(KeyError::Missing(_)) => (SigningKey::generate(), true),
        Err(error) => {
            eprintln!("{SIGNING_KEY_VAR} does not read: {error}");
            return ExitCode::FAILURE;
        }
    };

    if new {
        eprintln!(
            "# A new signing key. Put the first line in the issuer's secret store, nowhere else."
        );
        println!("{SIGNING_KEY_VAR}={}", key.reveal_base64());
    } else {
        eprintln!("# The public half of {SIGNING_KEY_VAR}.");
    }
    eprintln!("# The verifiers' keys: add this one beside any they hold (comma separated).");
    println!("{PUBLIC_KEYS_VAR}={}", key.public_key());
    eprintln!("# The key id each token's header names (kid).");
    println!("# kid {}", key.key_id());
    ExitCode::SUCCESS
}
