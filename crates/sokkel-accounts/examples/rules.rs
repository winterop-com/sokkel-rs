//! The rules alone, with no database: emails, passwords and their hashes,
//! session tokens and how long they last, the lockout, roles and the
//! setup code.
//!
//! ```sh
//! cargo run --example rules
//! ```

use std::time::{Duration, Instant};

use chrono::{TimeDelta, Utc};
use sokkel_accounts::{
    Email, HashingPolicy, Lockout, LockoutPolicy, PasswordRules, Role, RoleSet, SessionPolicy,
    SessionToken, SetupCode, hash_password, needs_rehash, verify_password,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Access {
    Reader,
    Writer,
    Owner,
}

impl Role for Access {
    const ALL: &'static [Access] = &[Access::Reader, Access::Writer, Access::Owner];

    fn name(self) -> &'static str {
        match self {
            Access::Reader => "reader",
            Access::Writer => "writer",
            Access::Owner => "owner",
        }
    }

    /// The owner may do anything; a writer may also read.
    fn implies(self, other: Access) -> bool {
        self == other
            || self == Access::Owner
            || (self == Access::Writer && other == Access::Reader)
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Emails: kept as typed, compared normalized.
    let email = Email::parse("  Ada@Example.org ")?;
    println!(
        "email {:?}, normalized {:?}",
        email.as_str(),
        email.normalized()
    );
    println!("{:?} -> {:?}", "ada@", Email::parse("ada@").err());

    // Passwords: length rules, then argon2id.
    let rules = PasswordRules::default();
    for typed in ["hunter2", "correct horse battery"] {
        match rules.check(typed) {
            Ok(password) => {
                let hash = hash_password(password.reveal())?;
                println!("{typed:?}: stored as {}...", &hash[..31]);
                println!("  verifies: {}", verify_password(typed, &hash));
                println!(
                    "  'Correct horse battery' verifies: {}",
                    verify_password("Correct horse battery", &hash)
                );
            }
            Err(e) => println!("{typed:?}: {e}"),
        }
    }

    // Hashing policies: a hash made under a weaker one (here the earlier
    // default, 19 MiB and two passes) still verifies, and is worth making
    // again under the default (64 MiB, three passes) at the next sign-in.
    let earlier = HashingPolicy::new(19 * 1024, 2, 1).hash("correct horse battery")?;
    println!(
        "a hash of 19 MiB: verifies {}, needs a rehash {}",
        verify_password("correct horse battery", &earlier),
        needs_rehash(&earlier)
    );

    // Sessions: a token for the client, its hash for storage.
    let token = SessionToken::generate();
    println!(
        "a token of {} characters; stored: {:?}; printed: {token:?}",
        token.as_str().len(),
        token.hash()
    );
    let policy = SessionPolicy::default();
    let opened = Utc::now();
    for days in [29, 31] {
        let now = opened + TimeDelta::days(days);
        println!(
            "unused for {days} days: {}",
            if policy.lapsed(opened, opened, now) {
                "ended"
            } else {
                "alive"
            }
        );
    }

    // The lockout: three failures within ten minutes.
    let lockout = Lockout::new(LockoutPolicy::new(3, Duration::from_secs(600)));
    let key = Email::normalize("ADA@example.org");
    let start = Instant::now();
    for minute in 0..3 {
        lockout.record_failure_at(&key, start + Duration::from_secs(60 * minute));
    }
    let now = start + Duration::from_secs(180);
    println!(
        "after three wrong passwords: locked for {:?} more",
        lockout.retry_after_at(&key, now)
    );

    // Roles: the application's, with its own implications.
    let mut roles = RoleSet::new([Access::Reader]);
    roles.grant(Access::Writer);
    roles.revoke(Access::Reader);
    println!(
        "roles {:?}: may read {}, may own {}",
        roles.names(),
        roles.allows(Access::Reader),
        roles.allows(Access::Owner)
    );

    // The first-run claim's code, printed for the operator only.
    let code = SetupCode::generate();
    println!(
        "setup code {}; typed in lower case it matches: {}",
        code.as_str(),
        code.matches(&code.as_str().to_lowercase())
    );
    Ok(())
}
