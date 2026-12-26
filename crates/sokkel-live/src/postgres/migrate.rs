//! The relay's tables, as sqlx migrations with their own history.

use std::sync::LazyLock;

use sqlx::SqlSafeStr;
use sqlx::migrate::{Migration, MigrationType, Migrator};

/// The table that records which of this crate's migrations ran. The
/// application's own `_sqlx_migrations` is a different table.
pub const MIGRATIONS_TABLE: &str = "_sokkel_live_migrations";

/// The migrations that make the relay's tables, in order. Each is applied
/// once, in its own transaction; new versions of the crate only add to
/// the list.
const MIGRATIONS: &[(i64, &str, &str)] = &[
    (1, "relay", include_str!("../../migrations/0001_relay.sql")),
    (
        2,
        "interest",
        include_str!("../../migrations/0002_interest.sql"),
    ),
];

/// The relay's table as a sqlx [`Migrator`]. It records what ran in its
/// own table ([`MIGRATIONS_TABLE`]), so its versions never collide with
/// the application's migrations. Run it beside the application's own:
///
/// ```no_run
/// # async fn start(pool: sqlx::PgPool) -> Result<(), sqlx::migrate::MigrateError> {
/// // sqlx::migrate!().run(&pool).await?; // the application's tables
/// sokkel_live::postgres::MIGRATOR.run(&pool).await?;
/// # Ok(()) }
/// ```
///
/// In tests with `#[sqlx::test]`, pass it as the migrator. If a test uses
/// the application's migrator, run it at the top of the test:
///
/// ```no_run
/// # mod app { pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate::Migrator::DEFAULT; }
/// #[sqlx::test(migrator = "sokkel_live::postgres::MIGRATOR")]
/// async fn relay_only(pool: sqlx::PgPool) { /* ... */ }
///
/// #[sqlx::test(migrator = "app::MIGRATOR")]
/// async fn with_the_app(pool: sqlx::PgPool) -> Result<(), sqlx::migrate::MigrateError> {
///     sokkel_live::postgres::MIGRATOR.run(&pool).await?;
///     Ok(())
/// }
/// ```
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
