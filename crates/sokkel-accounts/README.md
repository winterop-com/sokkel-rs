# sokkel-accounts

Accounts for HTTP services: who someone is, how they prove it, how long
they stay signed in, and what they may do. Normalized emails, password
rules and argon2id hashing, opaque session tokens stored hashed, a lockout
for repeated wrong passwords, role sets over the application's own role
type, and a first-run claim with a setup code. With the `postgres` feature
it keeps accounts and sessions in its own tables; with the `axum` feature a
handler takes the signed-in account as an extractor.

- [Quick start](#quick-start)
- [What it does](#what-it-does)
- [The tables](#the-tables)
- [Axum](#axum)
- [Security notes](#security-notes)
- [Examples](#examples)
- [Features and dependencies](#features-and-dependencies)
- [Not included](#not-included)

The API documentation (`cargo doc -p sokkel-accounts --open`) is the full
guide, with a tested example for every part.

## Quick start

```rust
use sokkel_accounts::postgres::{Accounts, Error, MIGRATOR};
use sokkel_accounts::{Role, RoleSet};

/// What an account may do: the application's own roles.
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

    // An admin may do what a member may.
    fn implies(self, other: Access) -> bool {
        self == other || self == Access::Admin
    }
}

async fn start(pool: sqlx::PgPool) -> Result<(), Error> {
    MIGRATOR.run(&pool).await.map_err(sqlx::Error::from)?;
    let accounts = Accounts::<Access>::new(pool);

    let new = accounts
        .sign_up("ada@example.org", "correct horse battery", RoleSet::new([Access::Member]), "Laptop")
        .await?;
    // Send new.token.as_str() to the client, once. Each request after:
    let caller = accounts.authenticate(new.token.as_str()).await?;
    assert!(caller.is_some_and(|c| c.may(Access::Member)));

    accounts.sign_in("ada@example.org", "correct horse battery", "Phone").await?;
    accounts.sign_out(new.token.as_str()).await?;
    Ok(())
}
```

## What it does

- **Emails** are trimmed and checked for shape, kept as typed and compared
  in lower case: `Ada@Example.org` and `ada@example.org` are one account.
- **Passwords** keep `PasswordRules` (10 characters or more, 1024 bytes or
  fewer by default; nothing about kinds of characters) and are hashed with
  argon2id as PHC strings, which record their parameters, so hashes made
  with other parameters keep verifying. `needs_rehash` says when one is
  worth hashing again.
- **Sessions** are random 256-bit tokens; only their SHA-256 is stored. A
  `SessionPolicy` ends one after an idle time (30 days by default), each
  use renewing it, and optionally at a maximum age. Signing out deletes it
  at once; signing out everywhere deletes all of an account's.
- **The lockout** counts wrong passwords per normalized email: 5 within 15
  minutes (both parameters) lock that email until the oldest of them is
  15 minutes old, whatever the password. A success clears the count.
- **Roles** are the application's: a type implementing `Role` (stable
  names, which roles imply which). A `RoleSet` holds an account's, with
  `grant`, `revoke` and `allows`; what each role may do stays in the
  application's checks.
- **The first-run claim**: a `SetupCode` made at start-up and printed in
  the log lets whoever reads it make the first administrator, once. Wrong
  codes are locked out like wrong passwords.

## The tables

`postgres::MIGRATOR` makes three tables and records what it ran in
`_sokkel_accounts_migrations`, apart from the application's own history:

| Table | Holds |
|---|---|
| `sokkel_accounts` | id (UUID v7), the email as typed and its unique normalized key, the password's hash, role names, when it was made |
| `sokkel_account_sessions` | the token's SHA-256, the account, the device's label, when it opened and was last used |
| `sokkel_accounts_claim` | one row once the installation is claimed |

The application keeps the rest of what it knows about an account in its
own tables, referencing `sokkel_accounts (id)`; `sign_up_in` writes the
account in the application's transaction.

## Axum

```rust
use axum::{Router, routing::get};
use sokkel_accounts::axum::SignedIn;
use sokkel_accounts::postgres::{Accounts, Caller};
use sokkel_problems::Problem;

async fn admin_only(signed_in: SignedIn<Caller<Access>>) -> Result<&'static str, Problem> {
    signed_in.account.require(Access::Admin)?; // 403 forbidden otherwise
    Ok("welcome")
}

fn router(accounts: Accounts<Access>) -> Router {
    Router::new().route("/admin", get(admin_only)).with_state(accounts)
}
```

`SignedIn` reads `Authorization: Bearer <token>`, or a cookie the state
names, and asks the state's `Authenticator` (which `Accounts` is; a state
with more in it implements it by handing the token on). Without a live
session the answer is `401 unauthorized` as an RFC 9457 problem. The
flows' errors convert to problems with stable codes: `bad_email`,
`weak_password`, `email_taken`, `bad_credentials`, `locked_out`,
`bad_setup_code`, `too_many_tries`, `claimed`.

## Security notes

- Passwords: argon2id (19 MiB, 2 passes, 1 lane), a random salt per hash,
  only the hash stored, constant-time comparison of the result. An email
  without an account is refused after the same argon2 work as a wrong
  password, so timing does not tell which emails have accounts.
- Session tokens: 256 bits from the operating system's randomness through
  a cryptographic generator; only the SHA-256 stored, looked up by it, so
  no secret is compared byte by byte and a copy of the database holds no
  working token.
- Setup codes: 60 bits, compared in constant time, guarded by the lockout.
- Nothing is logged by this crate. `Password`, `SessionToken` and
  `SetupCode` print as `hidden` and have no `Display`. Never log a
  request's `Authorization` or `Cookie` header or a sign-in's body.
- Lockout counts are per process and lost on a restart.

## Examples

- `cargo run --example rules`: the rules alone, no database.
- `cargo run --example server`: an axum server with claiming, sign-up,
  sign-in, sign-out, a route for signed-in accounts, an admin-only route
  and the lockout (with `Retry-After`). Needs `DATABASE_URL`;
  `-- check` runs every route once in-process and exits.

## Features and dependencies

| Feature | Default | Adds |
|---|---|---|
| `postgres` | yes | the tables, migrations and flows (sqlx, tokio, uuid) |
| `axum` | yes | the extractor and problems for the errors (axum, sokkel-problems) |

The core needs argon2 (hashing), sha2 (token hashes), rand (salts, tokens,
codes), subtle (constant-time comparison), chrono (session times), serde
and thiserror. Without features it does no I/O.

## Not included

Changing or resetting a password and verifying an email (they need mail
and a token flow of their own), disabling an account, listing an
account's sessions, multi-factor sign-in and passkeys, and a lockout
shared between processes.
