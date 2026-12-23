//! Access tokens issued and verified: the round trip, every check a
//! verifier makes, and rotation, with no storage.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, TimeDelta, Utc};
use ed25519_dalek::Signer;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sokkel_accounts::access::{
    IssueError, Issuer, MAX_TOKEN_BYTES, SigningKey, Subject, Verifier, VerifyError,
};
use sokkel_accounts::{AccountId, Email, Role, RoleSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Access {
    Member,
    Admin,
}

impl Role for Access {
    const ALL: &'static [Access] = &[Access::Member, Access::Admin];

    fn name(self) -> &'static str {
        match self {
            Access::Member => "member",
            Access::Admin => "admin",
        }
    }
}

const ISSUER: &str = "https://accounts.example.org";
const AUDIENCE: &str = "orders-eu";
const SEED: [u8; 32] = [7; 32];

fn key() -> SigningKey {
    SigningKey::from_bytes(&SEED).unwrap()
}

fn issuer() -> Issuer {
    Issuer::new(key(), ISSUER, [AUDIENCE, "orders-us"])
}

fn verifier() -> Verifier {
    Verifier::new(ISSUER, AUDIENCE).with_key(key().public_key())
}

fn ada() -> Subject<Access> {
    Subject::new(
        AccountId::new(uuid::Uuid::now_v7()),
        Email::parse("Ada@Example.org").unwrap(),
    )
    .with_name("Ada Lovelace")
    .with_roles(RoleSet::new([Access::Member]))
}

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// A token with this header and these claims, signed by the key with
/// `seed` as an issuer would (or not, as the header says).
fn signed(seed: &[u8; 32], header: &Value, claims: &Value) -> String {
    let input = format!(
        "{}.{}",
        b64(header.to_string().as_bytes()),
        b64(claims.to_string().as_bytes())
    );
    let signature = ed25519_dalek::SigningKey::from_bytes(seed).sign(input.as_bytes());
    format!("{input}.{}", b64(&signature.to_bytes()))
}

fn header() -> Value {
    json!({"alg": "EdDSA", "typ": "at+jwt", "kid": key().key_id().as_str()})
}

fn claims(subject: &Subject<Access>) -> Value {
    let iat = now().timestamp();
    json!({
        "iss": ISSUER, "sub": subject.account, "aud": AUDIENCE,
        "iat": iat, "nbf": iat, "exp": iat + 300,
        "email": subject.email.as_str(), "name": "Ada Lovelace", "roles": ["member"],
    })
}

/// The parts of a token, decoded.
fn parts(token: &str) -> (Value, Value) {
    let mut parts = token.split('.');
    let mut next =
        || serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts.next().unwrap()).unwrap()).unwrap();
    (next(), next())
}

#[test]
fn a_token_round_trips() {
    let ada = ada();
    let token = issuer().issue_at(&ada, AUDIENCE, 5, now()).unwrap();
    assert_eq!(token.expires_at(), now() + TimeDelta::minutes(5));

    let claims = verifier()
        .verify_at::<Access>(token.as_str(), now() + TimeDelta::minutes(1))
        .unwrap();
    assert_eq!(claims.account, ada.account);
    assert_eq!(claims.email.as_str(), "Ada@Example.org");
    assert_eq!(claims.name.as_deref(), Some("Ada Lovelace"));
    assert_eq!(claims.roles, RoleSet::new([Access::Member]));
    assert_eq!(
        (claims.issuer.as_str(), claims.audience.as_str()),
        (ISSUER, AUDIENCE)
    );
    assert_eq!(
        (claims.issued_at, claims.expires_at),
        (now(), now() + TimeDelta::minutes(5))
    );
    assert_eq!(&claims.key_id, key().key_id());
    assert_eq!(claims.into_subject(), ada);
}

#[test]
fn the_token_has_the_documented_form() {
    let ada = ada();
    let token = issuer().issue_at(&ada, AUDIENCE, 5, now()).unwrap();
    let (header, claims) = parts(token.as_str());
    assert_eq!(
        header,
        json!({"alg": "EdDSA", "typ": "at+jwt", "kid": key().key_id().as_str()})
    );
    assert_eq!(claims, self::claims(&ada));
}

#[test]
fn a_subject_without_name_or_roles_leaves_them_out() {
    let plain = Subject::<Access>::new(ada().account, Email::parse("ada@example.org").unwrap());
    let token = issuer().issue_at(&plain, AUDIENCE, 5, now()).unwrap();
    let (_, claims) = parts(token.as_str());
    assert!(claims.get("name").is_none() && claims.get("roles").is_none());
    let claims = verifier()
        .verify_at::<Access>(token.as_str(), now())
        .unwrap();
    assert!(claims.name.is_none() && claims.roles.is_empty());
}

#[test]
fn a_phone_number_round_trips_as_the_openid_claim() {
    let ada = ada().with_phone("+4722000000");
    let token = issuer().issue_at(&ada, AUDIENCE, 5, now()).unwrap();
    let (_, payload) = parts(token.as_str());
    assert_eq!(payload["phone_number"], "+4722000000");
    assert!(payload.get("phone").is_none());
    let claims = verifier()
        .verify_at::<Access>(token.as_str(), now())
        .unwrap();
    assert_eq!(claims.phone.as_deref(), Some("+4722000000"));
    assert_eq!(claims.into_subject(), ada);
}

#[test]
fn a_subject_without_a_phone_number_leaves_it_out() {
    let token = issuer().issue_at(&ada(), AUDIENCE, 5, now()).unwrap();
    let (_, payload) = parts(token.as_str());
    assert!(payload.get("phone_number").is_none());
    let claims = verifier()
        .verify_at::<Access>(token.as_str(), now())
        .unwrap();
    assert!(claims.phone.is_none());
}

#[test]
fn a_token_from_before_the_phone_number_still_verifies() {
    // The claims an issuer wrote before it knew of phone numbers, signed
    // with the same key.
    let ada = ada();
    let old = signed(&SEED, &header(), &claims(&ada));
    let claims = verifier().verify_at::<Access>(&old, now()).unwrap();
    assert_eq!(claims.account, ada.account);
    assert_eq!(claims.name.as_deref(), Some("Ada Lovelace"));
    assert!(claims.phone.is_none());
    assert_eq!(claims.into_subject(), ada);
}

#[test]
fn another_audience_or_issuer_is_refused() {
    let token = issuer().issue_at(&ada(), "orders-us", 5, now()).unwrap();
    assert_eq!(
        verifier().verify_at::<Access>(token.as_str(), now()),
        Err(VerifyError::Audience)
    );

    let elsewhere = Issuer::new(key(), "https://elsewhere.example.org", [AUDIENCE]);
    let token = elsewhere.issue_at(&ada(), AUDIENCE, 5, now()).unwrap();
    assert_eq!(
        verifier().verify_at::<Access>(token.as_str(), now()),
        Err(VerifyError::Issuer)
    );
}

#[test]
fn an_audience_list_naming_the_verifier_is_accepted() {
    let mut claims = claims(&ada());
    claims["aud"] = json!(["reports", AUDIENCE]);
    let token = signed(&SEED, &header(), &claims);
    assert!(verifier().verify_at::<Access>(&token, now()).is_ok());
    claims["aud"] = json!(["reports"]);
    let token = signed(&SEED, &header(), &claims);
    assert_eq!(
        verifier().verify_at::<Access>(&token, now()),
        Err(VerifyError::Audience)
    );
}

#[test]
fn an_expired_token_is_refused_after_the_leeway() {
    let token = issuer().issue_at(&ada(), AUDIENCE, 5, now()).unwrap();
    let expiry = now() + TimeDelta::minutes(5);
    let verifier = verifier();
    assert!(
        verifier
            .verify_at::<Access>(token.as_str(), expiry + TimeDelta::seconds(29))
            .is_ok()
    );
    assert_eq!(
        verifier.verify_at::<Access>(token.as_str(), expiry + TimeDelta::seconds(30)),
        Err(VerifyError::Expired)
    );
    let strict = verifier.with_leeway(std::time::Duration::ZERO);
    assert_eq!(
        strict.verify_at::<Access>(token.as_str(), expiry),
        Err(VerifyError::Expired)
    );
}

#[test]
fn a_token_not_yet_valid_is_refused() {
    let token = issuer().issue_at(&ada(), AUDIENCE, 5, now()).unwrap();
    assert!(
        verifier()
            .verify_at::<Access>(token.as_str(), now() - TimeDelta::seconds(30))
            .is_ok()
    );
    assert_eq!(
        verifier().verify_at::<Access>(token.as_str(), now() - TimeDelta::seconds(31)),
        Err(VerifyError::NotYetValid)
    );

    // A not-before later than issuing is kept to.
    let mut claims = claims(&ada());
    claims["nbf"] = json!(now().timestamp() + 120);
    let token = signed(&SEED, &header(), &claims);
    assert_eq!(
        verifier().verify_at::<Access>(&token, now() + TimeDelta::seconds(60)),
        Err(VerifyError::NotYetValid)
    );
    assert!(
        verifier()
            .verify_at::<Access>(&token, now() + TimeDelta::seconds(120))
            .is_ok()
    );
}

#[test]
fn a_tampered_payload_is_refused() {
    let token = issuer().issue_at(&ada(), AUDIENCE, 5, now()).unwrap();
    let [header, _, signature]: [&str; 3] = token
        .as_str()
        .split('.')
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    let mut claims = claims(&ada());
    claims["roles"] = json!(["member", "admin"]);
    claims["exp"] = json!(now().timestamp() + 24 * 3600);
    let forged = format!(
        "{header}.{}.{signature}",
        b64(claims.to_string().as_bytes())
    );
    assert_eq!(
        verifier().verify_at::<Access>(&forged, now()),
        Err(VerifyError::Signature)
    );
}

#[test]
fn a_tampered_signature_is_refused() {
    let token = issuer().issue_at(&ada(), AUDIENCE, 5, now()).unwrap();
    let (input, signature) = token.as_str().rsplit_once('.').unwrap();
    let mut bytes = URL_SAFE_NO_PAD.decode(signature).unwrap();
    bytes[10] ^= 1;
    let forged = format!("{input}.{}", b64(&bytes));
    assert_eq!(
        verifier().verify_at::<Access>(&forged, now()),
        Err(VerifyError::Signature)
    );

    // Signed by another key that claims this key's id.
    let forged = signed(&[8; 32], &header(), &claims(&ada()));
    assert_eq!(
        verifier().verify_at::<Access>(&forged, now()),
        Err(VerifyError::Signature)
    );

    // A signature cut short.
    let forged = format!("{input}.{}", b64(&bytes[..63]));
    assert_eq!(
        verifier().verify_at::<Access>(&forged, now()),
        Err(VerifyError::Signature)
    );
}

#[test]
fn an_unknown_key_is_refused() {
    let other = SigningKey::from_bytes(&[8; 32]).unwrap();
    let token = Issuer::new(other.clone(), ISSUER, [AUDIENCE])
        .issue_at(&ada(), AUDIENCE, 5, now())
        .unwrap();
    assert_eq!(
        verifier().verify_at::<Access>(token.as_str(), now()),
        Err(VerifyError::UnknownKey(other.key_id().to_string()))
    );
    // No key id at all.
    let token = signed(
        &SEED,
        &json!({"alg": "EdDSA", "typ": "at+jwt"}),
        &claims(&ada()),
    );
    assert_eq!(
        verifier().verify_at::<Access>(&token, now()),
        Err(VerifyError::Malformed)
    );
}

/// HMAC-SHA256 (RFC 2104), for a token as an attacker would make it.
fn hmac_sha256(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut block = [0u8; 64];
    block[..key.len()].copy_from_slice(key);
    let pad = |byte: u8| block.iter().map(|b| b ^ byte).collect::<Vec<_>>();
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .to_vec()
}

#[test]
fn alg_none_and_hs256_are_refused() {
    let input = |alg: &str| {
        format!(
            "{}.{}",
            b64(
                json!({"alg": alg, "typ": "at+jwt", "kid": key().key_id().as_str()})
                    .to_string()
                    .as_bytes()
            ),
            b64(claims(&ada()).to_string().as_bytes())
        )
    };

    // `none`: no signature at all.
    for token in [format!("{}.", input("none")), format!("{}.", input("None"))] {
        assert!(matches!(
            verifier().verify_at::<Access>(&token, now()),
            Err(VerifyError::Algorithm(_))
        ));
    }

    // HS256 keyed with the public key, which a verifier confusing
    // algorithms would accept.
    let unsigned = input("HS256");
    let mac = hmac_sha256(key().public_key().as_bytes(), unsigned.as_bytes());
    let token = format!("{unsigned}.{}", b64(&mac));
    assert_eq!(
        verifier().verify_at::<Access>(&token, now()),
        Err(VerifyError::Algorithm("HS256".into()))
    );

    for alg in ["ES256", "RS256", "Ed25519", "eddsa"] {
        let token = format!("{}.{}", input(alg), b64(&[0; 64]));
        assert_eq!(
            verifier().verify_at::<Access>(&token, now()),
            Err(VerifyError::Algorithm(alg.into()))
        );
    }
}

#[test]
fn malformed_and_too_long_tokens_are_refused() {
    let token = issuer().issue_at(&ada(), AUDIENCE, 5, now()).unwrap();
    let text = token.as_str();
    let (head, rest) = text.split_once('.').unwrap();
    for bad in [
        String::new(),
        "abc".into(),
        "a.b".into(),
        format!("{text}.more"),
        format!("{head}!.{rest}"),
        format!("{head}=.{rest}"),
        format!("{}.{rest}", b64(b"not json")),
        // Another type of token, or one with extensions to understand.
        signed(
            &SEED,
            &json!({"alg": "EdDSA", "typ": "JWT", "kid": key().key_id().as_str()}),
            &claims(&ada()),
        ),
        signed(
            &SEED,
            &json!({"alg": "EdDSA", "kid": key().key_id().as_str()}),
            &claims(&ada()),
        ),
        signed(
            &SEED,
            &json!({"alg": "EdDSA", "typ": "at+jwt", "kid": key().key_id().as_str(), "crit": ["exp"]}),
            &claims(&ada()),
        ),
        // Signed, but not claims this crate reads.
        signed(&SEED, &header(), &json!({"iss": ISSUER})),
        signed(&SEED, &header(), &{
            let mut c = claims(&ada());
            c["email"] = json!("not an email");
            c
        }),
        signed(&SEED, &header(), &{
            let mut c = claims(&ada());
            c["sub"] = json!("ada");
            c
        }),
    ] {
        assert_eq!(
            verifier().verify_at::<Access>(&bad, now()),
            Err(VerifyError::Malformed),
            "{bad}"
        );
    }

    let long = format!("{text}{}", "A".repeat(MAX_TOKEN_BYTES));
    assert_eq!(
        verifier().verify_at::<Access>(&long, now()),
        Err(VerifyError::TooLong)
    );
}

#[test]
fn unknown_role_names_are_left_out() {
    let mut claims = claims(&ada());
    claims["roles"] = json!(["member", "pilot"]);
    let token = signed(&SEED, &header(), &claims);
    let claims = verifier().verify_at::<Access>(&token, now()).unwrap();
    assert_eq!(claims.roles, RoleSet::new([Access::Member]));
}

#[test]
fn two_keys_rotate_without_refusing_a_token() {
    let (old, new) = (key(), SigningKey::from_bytes(&[9; 32]).unwrap());
    let ada = ada();
    let before = Issuer::new(old.clone(), ISSUER, [AUDIENCE])
        .issue_at(&ada, AUDIENCE, 5, now())
        .unwrap();

    // 1. The verifiers learn the new key beside the old one.
    let verifier = Verifier::new(ISSUER, AUDIENCE).with_keys([old.public_key(), new.public_key()]);
    assert!(verifier.verify_at::<Access>(before.as_str(), now()).is_ok());

    // 2. The issuer switches; tokens of either key verify.
    let after = Issuer::new(new.clone(), ISSUER, [AUDIENCE])
        .issue_at(&ada, AUDIENCE, 5, now())
        .unwrap();
    let claims = verifier.verify_at::<Access>(after.as_str(), now()).unwrap();
    assert_eq!(&claims.key_id, new.key_id());
    assert_eq!(
        &verifier
            .verify_at::<Access>(before.as_str(), now())
            .unwrap()
            .key_id,
        old.key_id()
    );

    // 3. The old key goes once its tokens have expired.
    let verifier = verifier.without_key(old.key_id());
    assert!(verifier.verify_at::<Access>(after.as_str(), now()).is_ok());
    assert_eq!(
        verifier.verify_at::<Access>(before.as_str(), now()),
        Err(VerifyError::UnknownKey(old.key_id().to_string()))
    );
}

#[test]
fn the_issuer_refuses_unknown_audiences_and_bad_lifetimes() {
    let issuer = issuer();
    assert!(matches!(
        issuer.issue_at(&ada(), "billing", 5, now()),
        Err(IssueError::UnknownAudience(a)) if a == "billing"
    ));
    for minutes in [0, Issuer::MAX_MINUTES + 1, u32::MAX] {
        assert!(matches!(
            issuer.issue_at(&ada(), AUDIENCE, minutes, now()),
            Err(IssueError::Lifetime(m)) if m == minutes
        ));
    }
    assert!(
        issuer
            .issue_at(&ada(), AUDIENCE, Issuer::MAX_MINUTES, now())
            .is_ok()
    );
    assert!(matches!(
        issuer.issue_at(
            &ada().with_name("x".repeat(MAX_TOKEN_BYTES)),
            AUDIENCE,
            5,
            now()
        ),
        Err(IssueError::TooLong)
    ));
}

#[test]
fn keys_read_from_the_environments_text_form() {
    let key = SigningKey::generate();
    let again = SigningKey::from_base64(&format!("{}\n", key.reveal_base64())).unwrap();
    assert_eq!(again.key_id(), key.key_id());
    let token = Issuer::new(again, ISSUER, [AUDIENCE])
        .issue(&ada(), AUDIENCE, 5)
        .unwrap();
    let verifier = Verifier::new(ISSUER, AUDIENCE).with_keys(
        sokkel_accounts::access::PublicKey::parse_list(&key.public_key().to_string()).unwrap(),
    );
    assert!(verifier.verify::<Access>(token.as_str()).is_ok());
}
