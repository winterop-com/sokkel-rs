//! The tables, as sqlx migrations with their own history.

use std::sync::LazyLock;

use sqlx::SqlSafeStr;
use sqlx::migrate::{Migration, MigrationType, Migrator};

/// The table that records which of this crate's migrations ran. The
/// application's own `_sqlx_migrations` is a different table.
///
/// ```
/// assert_eq!(sokkel_accounts::postgres::MIGRATIONS_TABLE, "_sokkel_accounts_migrations");
/// ```
pub const MIGRATIONS_TABLE: &str = "_sokkel_accounts_migrations";

/// The migrations that make the tables, in order. Each is applied once,
/// in its own transaction; new versions of the crate only add to the
/// list.
const MIGRATIONS: &[(i64, &str, &str)] = &[(
    1,
    "accounts",
    include_str!("../../migrations/0001_accounts.sql"),
)];

/// The tables (`sokkel_accounts`, `sokkel_account_sessions`,
/// `sokkel_accounts_claim`) as a sqlx [`Migrator`]. It records what ran in
/// its own table ([`MIGRATIONS_TABLE`]), so its versions never collide
/// with the application's. Run it beside the application's own migrations,
/// in either order:
///
/// ```no_run
/// # async fn start(pool: sqlx::PgPool) -> Result<(), sqlx::migrate::MigrateError> {
/// // sqlx::migrate!().run(&pool).await?; // the application's tables
/// sokkel_accounts::postgres::MIGRATOR.run(&pool).await?;
/// # Ok(()) }
/// ```
///
/// In tests with `#[sqlx::test]`, pass it as the migrator. If a test uses
/// the application's migrator, run it at the top of the test:
///
/// ```no_run
/// #[sqlx::test(migrator = "sokkel_accounts::postgres::MIGRATOR")]
/// async fn signs_in(pool: sqlx::PgPool) { /* ... */ }
/// ```
///
/// Some tables of an application belong to an account (a profile, an
/// address book) and refer to `sokkel_accounts (id)`. The migrations that
/// make such tables must run after this one.
pub static MIGRATOR: LazyLock<Migrator> = LazyLock::new(|| {
    let mut migrator = Migrator::with_migrations(
        MIGRATIONS
            .iter()
            .map(|(version, description, sql)| {
                Migration::new(
                    *version,
                    (*description).into(),
                    MigrationType::Simple,
                    sql.into_sql_str(),
                    false,
                )
            })
            .collect(),
    );
    migrator.dangerous_set_table_name(MIGRATIONS_TABLE);
    migrator
});
