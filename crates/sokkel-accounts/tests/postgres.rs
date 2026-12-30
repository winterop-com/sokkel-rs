//! The flows on Postgres: signing up and in, sessions, the lockout, roles
//! and the first-run claim, each on a fresh database.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use sha2::{Digest, Sha256};
use sokkel_accounts::postgres::{AccountId, Accounts, Error, MIGRATIONS_TABLE, MIGRATOR};
use sokkel_accounts::{
    HashingPolicy, LockoutPolicy, PasswordError, Role, RoleSet, SessionPolicy, SetupCode,
};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Access {
    Member,
    Editor,
    Admin,
}

impl Role for Access {
    const ALL: &'static [Access] = &[Access::Member, Access::Editor, Access::Admin];

    fn name(self) -> &'static str {
        match self {
            Access::Member => "member",
            Access::Editor => "editor",
            Access::Admin => "admin",
        }
    }

    fn implies(self, other: Access) -> bool {
        self == other || self == Access::Admin
    }
}

const PASSWORD: &str = "correct horse battery";

fn member() -> RoleSet<Access> {
    RoleSet::new([Access::Member])
}

async fn ada(accounts: &Accounts<Access>) -> sokkel_accounts::postgres::NewSession<Access> {
    accounts
        .sign_up("Ada@Example.org", PASSWORD, member(), "Laptop")
        .await
        .unwrap()
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn signing_up_signs_in(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool);
    let new = ada(&accounts).await;
    assert_eq!(new.account.email().as_str(), "Ada@Example.org");
    assert_eq!(new.account.roles(), &member());
    let caller = accounts
        .authenticate(new.token.as_str())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(caller.account, new.account.id());
    assert!(caller.may(Access::Member));
    assert!(!caller.may(Access::Editor));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn one_account_per_email_whatever_its_case(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool);
    ada(&accounts).await;
    let again = accounts
        .sign_up(" ada@example.ORG ", PASSWORD, member(), "")
        .await;
    assert!(matches!(again, Err(Error::EmailTaken)), "{again:?}");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn emails_and_passwords_are_checked(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool)
        .with_password_rules(sokkel_accounts::PasswordRules::new(12, 64));
    let bad = accounts.sign_up("nobody", PASSWORD, member(), "").await;
    assert!(matches!(bad, Err(Error::BadEmail)));
    let weak = accounts
        .sign_up("a@example.org", "too short", member(), "")
        .await;
    assert!(matches!(
        weak,
        Err(Error::WeakPassword(PasswordError::TooShort {
            min_chars: 12
        }))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn only_hashes_are_stored(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    let new = ada(&accounts).await;

    let hash: String = sqlx::query_scalar("select password_hash from sokkel_accounts")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(hash.starts_with("$argon2id$"));
    assert!(!hash.contains(PASSWORD));

    let (token_hash, label): (Vec<u8>, String) =
        sqlx::query_as("select token_hash, label from sokkel_account_sessions")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        token_hash,
        Sha256::digest(new.token.as_str().as_bytes()).to_vec()
    );
    assert_eq!(label, "Laptop");
    assert_eq!(format!("{:?}", new.token), "SessionToken(hidden)");
}

/// The stored password hash of the one account.
async fn stored_hash(pool: &PgPool) -> String {
    sqlx::query_scalar("select password_hash from sokkel_accounts")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn new_passwords_are_hashed_under_the_policy(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    assert_eq!(accounts.hashing_policy(), HashingPolicy::default());
    let small = HashingPolicy::new(8 * 1024, 1, 1);
    let accounts = accounts.with_hashing_policy(small);
    assert_eq!(accounts.hashing_policy(), small);
    ada(&accounts).await;
    assert!(
        stored_hash(&pool)
            .await
            .starts_with("$argon2id$v=19$m=8192,t=1,p=1$")
    );
}

/// An account made before the default grew: its next sign-in stores a
/// hash under the default, and later ones keep it.
#[sqlx::test(migrator = "MIGRATOR")]
async fn signing_in_rehashes_a_hash_made_under_the_earlier_default(pool: PgPool) {
    let earlier = Accounts::<Access>::new(pool.clone()).with_hashing_policy(HashingPolicy::new(
        19 * 1024,
        2,
        1,
    ));
    ada(&earlier).await;
    let old = stored_hash(&pool).await;
    assert!(old.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));

    let accounts = Accounts::<Access>::new(pool.clone());
    let wrong = accounts.sign_in("ada@example.org", "wrong horse", "").await;
    assert!(matches!(wrong, Err(Error::BadCredentials)));
    assert_eq!(
        stored_hash(&pool).await,
        old,
        "a wrong password changes nothing"
    );

    accounts
        .sign_in("ada@example.org", PASSWORD, "")
        .await
        .unwrap();
    let new = stored_hash(&pool).await;
    assert!(new.starts_with("$argon2id$v=19$m=65536,t=3,p=1$"), "{new}");
    assert!(sokkel_accounts::verify_password(PASSWORD, &new));

    accounts
        .sign_in("ada@example.org", PASSWORD, "")
        .await
        .unwrap();
    assert_eq!(stored_hash(&pool).await, new, "a current hash is kept");
    // The earlier policy finds the new hash stronger, and keeps it too.
    earlier
        .sign_in("ada@example.org", PASSWORD, "")
        .await
        .unwrap();
    assert_eq!(stored_hash(&pool).await, new);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_wrong_password_and_an_unknown_email_are_the_same_refusal(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool);
    ada(&accounts).await;
    let wrong = accounts
        .sign_in("ada@example.org", "wrong horse battery", "")
        .await;
    assert!(matches!(wrong, Err(Error::BadCredentials)));
    let unknown = accounts.sign_in("eve@example.org", PASSWORD, "").await;
    assert!(matches!(unknown, Err(Error::BadCredentials)));
    let nonsense = accounts.sign_in("nonsense", PASSWORD, "").await;
    assert!(matches!(nonsense, Err(Error::BadCredentials)));
    let right = accounts
        .sign_in(" ADA@example.org", PASSWORD, "Phone")
        .await
        .unwrap();
    assert_eq!(right.account.email().as_str(), "Ada@Example.org");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn five_wrong_passwords_lock_the_email(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool);
    ada(&accounts).await;
    accounts
        .sign_up("grace@example.org", PASSWORD, member(), "")
        .await
        .unwrap();
    for _ in 0..5 {
        let wrong = accounts.sign_in("ada@example.org", "wrong", "").await;
        assert!(matches!(wrong, Err(Error::BadCredentials)));
    }
    // Locked, whatever the case, even with the right password.
    let locked = accounts.sign_in("ADA@example.org", PASSWORD, "").await;
    let Err(Error::LockedOut { retry_after }) = locked else {
        panic!("not locked: {locked:?}")
    };
    assert!(retry_after <= Duration::from_secs(15 * 60));
    assert!(retry_after > Duration::from_secs(14 * 60));
    // Another email is not.
    accounts
        .sign_in("grace@example.org", PASSWORD, "")
        .await
        .unwrap();
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_success_clears_the_count(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool)
        .with_lockout_policy(LockoutPolicy::new(2, Duration::from_secs(60)));
    ada(&accounts).await;
    let _ = accounts.sign_in("ada@example.org", "wrong", "").await;
    accounts
        .sign_in("ada@example.org", PASSWORD, "")
        .await
        .unwrap();
    let _ = accounts.sign_in("ada@example.org", "wrong", "").await;
    accounts
        .sign_in("ada@example.org", PASSWORD, "")
        .await
        .unwrap();
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn sign_ins_at_the_same_time_do_not_pass_the_limit(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool);
    ada(&accounts).await;
    let mut tries = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let accounts = accounts.clone();
        tries.spawn(async move { accounts.sign_in("ada@example.org", "wrong", "").await });
    }
    let answers = tries.join_all().await;
    let checked = answers
        .iter()
        .filter(|answer| matches!(answer, Err(Error::BadCredentials)))
        .count();
    let refused = answers
        .iter()
        .filter(|answer| matches!(answer, Err(Error::LockedOut { .. })))
        .count();
    assert_eq!((checked, refused), (5, 15));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_database_error_is_not_a_wrong_password(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone())
        .with_lockout_policy(LockoutPolicy::new(2, Duration::from_secs(60)));
    ada(&accounts).await;
    sqlx::query("alter table sokkel_accounts rename to sokkel_accounts_away")
        .execute(&pool)
        .await
        .unwrap();
    for _ in 0..3 {
        let stopped = accounts.sign_in("ada@example.org", "wrong", "").await;
        assert!(matches!(stopped, Err(Error::Database(_))));
    }
    sqlx::query("alter table sokkel_accounts_away rename to sokkel_accounts")
        .execute(&pool)
        .await
        .unwrap();
    // The email is not locked: the password gets its check.
    let wrong = accounts.sign_in("ada@example.org", "wrong", "").await;
    assert!(matches!(wrong, Err(Error::BadCredentials)));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_session_unused_for_the_idle_time_ends(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    let new = ada(&accounts).await;
    sqlx::query("update sokkel_account_sessions set last_used_at = now() - interval '29 days'")
        .execute(&pool)
        .await
        .unwrap();
    // Still alive, and the use renews it.
    assert!(
        accounts
            .authenticate(new.token.as_str())
            .await
            .unwrap()
            .is_some()
    );
    let renewed: bool = sqlx::query_scalar(
        "select last_used_at > now() - interval '1 minute' from sokkel_account_sessions",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(renewed);

    sqlx::query("update sokkel_account_sessions set last_used_at = now() - interval '31 days'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        accounts
            .authenticate(new.token.as_str())
            .await
            .unwrap()
            .is_none()
    );
    let left: i64 = sqlx::query_scalar("select count(*) from sokkel_account_sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "a lapsed session is deleted");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn checking_a_session_does_not_renew_it(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    let new = ada(&accounts).await;
    sqlx::query("update sokkel_account_sessions set last_used_at = now() - interval '29 days'")
        .execute(&pool)
        .await
        .unwrap();
    let checked = accounts.check_session(new.token.as_str()).await.unwrap();
    assert_eq!(checked.unwrap().account, new.account.id());
    let untouched: bool = sqlx::query_scalar(
        "select last_used_at < now() - interval '28 days' from sokkel_account_sessions",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(untouched);

    sqlx::query("update sokkel_account_sessions set last_used_at = now() - interval '31 days'")
        .execute(&pool)
        .await
        .unwrap();
    let lapsed = accounts.check_session(new.token.as_str()).await.unwrap();
    assert!(lapsed.is_none());
    let left: i64 = sqlx::query_scalar("select count(*) from sokkel_account_sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "a lapsed session is deleted");
    assert!(
        accounts
            .check_session("not a token")
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_maximum_age_ends_a_session_in_use(pool: PgPool) {
    let day = Duration::from_secs(24 * 3600);
    let accounts = Accounts::<Access>::new(pool.clone())
        .with_session_policy(SessionPolicy::new(day).with_max_age(7 * day));
    let new = ada(&accounts).await;
    sqlx::query("update sokkel_account_sessions set created_at = now() - interval '8 days'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        accounts
            .authenticate(new.token.as_str())
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_renewal_interval_saves_writes(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone())
        .with_session_policy(SessionPolicy::default().with_renew_after(Duration::from_secs(3600)));
    let new = ada(&accounts).await;
    sqlx::query("update sokkel_account_sessions set last_used_at = now() - interval '10 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        accounts
            .authenticate(new.token.as_str())
            .await
            .unwrap()
            .is_some()
    );
    let untouched: bool = sqlx::query_scalar(
        "select last_used_at < now() - interval '9 minutes' from sokkel_account_sessions",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(untouched);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn signing_out_ends_one_session_and_everywhere_ends_all(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool);
    let laptop = ada(&accounts).await;
    let phone = accounts
        .sign_in("ada@example.org", PASSWORD, "Phone")
        .await
        .unwrap();
    let tablet = accounts
        .sign_in("ada@example.org", PASSWORD, "Tablet")
        .await
        .unwrap();

    accounts.sign_out(laptop.token.as_str()).await.unwrap();
    accounts.sign_out(laptop.token.as_str()).await.unwrap();
    assert!(
        accounts
            .authenticate(laptop.token.as_str())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        accounts
            .authenticate(phone.token.as_str())
            .await
            .unwrap()
            .is_some()
    );

    let ended = accounts
        .sign_out_everywhere(laptop.account.id())
        .await
        .unwrap();
    assert_eq!(ended, 2);
    assert!(
        accounts
            .authenticate(phone.token.as_str())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        accounts
            .authenticate(tablet.token.as_str())
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn roles_are_granted_and_revoked_and_seen_at_once(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool);
    let new = ada(&accounts).await;
    let id = new.account.id();

    let roles = accounts.grant(id, Access::Admin).await.unwrap();
    assert_eq!(roles.as_slice(), [Access::Member, Access::Admin]);
    let caller = accounts
        .authenticate(new.token.as_str())
        .await
        .unwrap()
        .unwrap();
    assert!(caller.may(Access::Editor), "admin implies editor");

    let roles = accounts.revoke(id, Access::Admin).await.unwrap();
    assert_eq!(roles, member());
    let caller = accounts
        .authenticate(new.token.as_str())
        .await
        .unwrap()
        .unwrap();
    assert!(!caller.may(Access::Editor));

    accounts
        .set_roles(id, RoleSet::new([Access::Editor]))
        .await
        .unwrap();
    let account = accounts.account(id).await.unwrap().unwrap();
    assert_eq!(account.roles().names(), ["editor"]);

    let nobody = AccountId::new(uuid::Uuid::nil());
    assert!(matches!(
        accounts.grant(nobody, Access::Admin).await,
        Err(Error::NoSuchAccount)
    ));
    assert!(matches!(
        accounts.set_roles(nobody, member()).await,
        Err(Error::NoSuchAccount)
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn an_unknown_stored_role_is_a_failure_not_a_guess(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    let new = ada(&accounts).await;
    sqlx::query("update sokkel_accounts set roles = '{pilot}'")
        .execute(&pool)
        .await
        .unwrap();
    let read = accounts.authenticate(new.token.as_str()).await;
    let Err(error @ Error::Corrupt(_)) = read else {
        panic!("not corrupt: {read:?}")
    };
    assert!(error.is_failure());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn signing_up_in_a_transaction_rolls_back_with_it(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    {
        let mut tx = pool.begin().await.unwrap();
        accounts
            .sign_up_in(&mut tx, "ada@example.org", PASSWORD, member(), "")
            .await
            .unwrap();
        // A taken email inside the transaction leaves it usable.
        let again = accounts
            .sign_up_in(&mut tx, "ADA@example.org", PASSWORD, member(), "")
            .await;
        assert!(matches!(again, Err(Error::EmailTaken)));
        sqlx::query("select 1").execute(&mut *tx).await.unwrap();
        tx.rollback().await.unwrap();
    }
    let email = sokkel_accounts::Email::parse("ada@example.org").unwrap();
    assert!(accounts.account_by_email(&email).await.unwrap().is_none());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn the_installation_is_claimed_once_with_the_code(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool);
    let code = SetupCode::new("K7QM-2XPA-9TRD");
    let admin = RoleSet::new([Access::Admin]);
    assert!(!accounts.is_claimed().await.unwrap());

    let wrong = accounts
        .claim(
            &code,
            "K7QM-2XPA-9TRE",
            "ada@example.org",
            PASSWORD,
            admin.clone(),
            "",
        )
        .await;
    assert!(matches!(wrong, Err(Error::BadSetupCode)));
    let weak = accounts
        .claim(
            &code,
            "k7qm2xpa9trd",
            "ada@example.org",
            "short",
            admin.clone(),
            "",
        )
        .await;
    assert!(matches!(weak, Err(Error::WeakPassword(_))));

    let first = accounts
        .claim(
            &code,
            "k7qm 2xpa 9trd",
            "ada@example.org",
            PASSWORD,
            admin.clone(),
            "Laptop",
        )
        .await
        .unwrap();
    assert!(first.account.roles().contains(Access::Admin));
    assert!(
        accounts
            .authenticate(first.token.as_str())
            .await
            .unwrap()
            .is_some()
    );
    assert!(accounts.is_claimed().await.unwrap());

    let second = accounts
        .claim(
            &code,
            "K7QM-2XPA-9TRD",
            "eve@example.org",
            PASSWORD,
            admin,
            "",
        )
        .await;
    assert!(matches!(second, Err(Error::Claimed)));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn wrong_setup_codes_lock_claiming(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool);
    let code = SetupCode::new("K7QM-2XPA-9TRD");
    let admin = RoleSet::new([Access::Admin]);
    for _ in 0..5 {
        let wrong = accounts
            .claim(
                &code,
                "guess",
                "ada@example.org",
                PASSWORD,
                admin.clone(),
                "",
            )
            .await;
        assert!(matches!(wrong, Err(Error::BadSetupCode)));
    }
    let locked = accounts
        .claim(
            &code,
            "K7QM-2XPA-9TRD",
            "ada@example.org",
            PASSWORD,
            admin,
            "",
        )
        .await;
    assert!(
        matches!(locked, Err(Error::TooManyTries { .. })),
        "{locked:?}"
    );
    // Signing in is counted apart.
    assert!(matches!(
        accounts.sign_in("ada@example.org", PASSWORD, "").await,
        Err(Error::BadCredentials)
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn two_claims_at_once_make_one_admin(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    let code = SetupCode::new("K7QM-2XPA-9TRD");
    let claim = |email: &'static str| {
        let accounts = accounts.clone();
        let code = code.clone();
        tokio::spawn(async move {
            accounts
                .claim(
                    &code,
                    "K7QM-2XPA-9TRD",
                    email,
                    PASSWORD,
                    RoleSet::new([Access::Admin]),
                    "",
                )
                .await
        })
    };
    let (a, b) = (claim("ada@example.org"), claim("grace@example.org"));
    let results = [a.await.unwrap(), b.await.unwrap()];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(results.iter().any(|r| matches!(r, Err(Error::Claimed))));
    let admins: i64 = sqlx::query_scalar("select count(*) from sokkel_accounts")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(admins, 1);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn lapsed_sessions_are_swept(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    let old = ada(&accounts).await;
    let fresh = accounts
        .sign_in("ada@example.org", PASSWORD, "")
        .await
        .unwrap();
    sqlx::query(
        "update sokkel_account_sessions set last_used_at = now() - interval '40 days'
         where token_hash = $1",
    )
    .bind(old.token.hash().as_bytes().as_slice())
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(accounts.sweep_sessions().await.unwrap(), 1);
    assert!(
        accounts
            .authenticate(fresh.token.as_str())
            .await
            .unwrap()
            .is_some()
    );
}

#[sqlx::test(migrations = false)]
async fn migrations_have_their_own_history(pool: PgPool) {
    MIGRATOR.run(&pool).await.unwrap();
    MIGRATOR.run(&pool).await.unwrap();
    let ran: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select count(*) from {MIGRATIONS_TABLE}"
    )))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ran, 1);
    let theirs: bool = sqlx::query_scalar("select to_regclass('_sqlx_migrations') is null")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(theirs, "the application's history table is left alone");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn text_with_a_nul_is_refused_before_the_database(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool)
        .with_lockout_policy(LockoutPolicy::new(2, Duration::from_secs(60)));
    let bad = "a\0@example.org";
    let up = accounts.sign_up(bad, PASSWORD, member(), "").await;
    assert!(matches!(up, Err(Error::BadEmail)), "{up:?}");
    for _ in 0..2 {
        let wrong = accounts.sign_in(bad, PASSWORD, "").await;
        assert!(matches!(wrong, Err(Error::BadCredentials)), "{wrong:?}");
    }
    // Each try had an answer, so it counts.
    let locked = accounts.sign_in(bad, PASSWORD, "").await;
    assert!(matches!(locked, Err(Error::LockedOut { .. })), "{locked:?}");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_label_with_a_nul_signs_in(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    ada(&accounts).await;
    let new = accounts
        .sign_in("ada@example.org", PASSWORD, "Fire\0fox")
        .await
        .unwrap();
    let label: String =
        sqlx::query_scalar("select label from sokkel_account_sessions where token_hash = $1")
            .bind(new.token.hash().as_bytes().as_slice())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(label, "Firefox");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn an_account_with_an_address_that_sign_up_now_refuses_still_signs_in(pool: PgPool) {
    let accounts = Accounts::<Access>::new(pool.clone());
    let id = ada(&accounts).await.account.id();
    // As an earlier version stored it.
    let kept = "Ada Lovelace\t@Example.org";
    sqlx::query("update sokkel_accounts set email = $1, email_key = $2")
        .bind(kept)
        .bind(kept.to_lowercase())
        .execute(&pool)
        .await
        .unwrap();
    let new = accounts.sign_in(kept, PASSWORD, "").await.unwrap();
    assert_eq!(new.account.id(), id);
    assert_eq!(new.account.email().as_str(), kept);
    let read = accounts.account(id).await.unwrap().unwrap();
    assert_eq!(read.email().as_str(), kept);
}

#[sqlx::test(migrations = false)]
async fn signing_up_hashes_before_it_takes_a_connection(
    _: PgPoolOptions,
    options: PgConnectOptions,
) {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    MIGRATOR.run(&pool).await.unwrap();
    // A hash that takes some time: many passes over little memory.
    let accounts = Accounts::<Access>::new(pool.clone())
        .with_hashing_policy(HashingPolicy::new(1024, 2_000, 1));
    let signing_up = tokio::spawn({
        let accounts = accounts.clone();
        async move {
            accounts
                .sign_up("ada@example.org", PASSWORD, member(), "")
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    // The one connection of the pool is free while the hash runs. (If the
    // hash is done already, it is free too.)
    let free = pool.try_acquire();
    assert!(free.is_some(), "the sign-up holds the only connection");
    drop(free);
    signing_up.await.unwrap().unwrap();
    pool.close().await;
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn sessions_that_never_lapse_are_not_swept(pool: PgPool) {
    let forever = SessionPolicy::new(Duration::MAX).with_max_age(Duration::MAX);
    let accounts = Accounts::<Access>::new(pool).with_session_policy(forever);
    let new = ada(&accounts).await;
    assert_eq!(accounts.sweep_sessions().await.unwrap(), 0);
    let caller = accounts.authenticate(new.token.as_str()).await.unwrap();
    assert!(caller.is_some());
}
