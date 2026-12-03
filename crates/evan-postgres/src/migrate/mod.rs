//! The migrations that create and change the schema of the log
//!
//! Each migration is an SQL file in the `migrations` directory of the crate.
//! The crate embeds the files when it compiles, so an application needs no
//! file at run time. The migrations of `sqlx` apply them in the order of
//! their versions and record each applied version.
//!
//! A released migration must not change. The record holds a checksum of each
//! applied file, and a changed file no longer agrees with it. To change the
//! schema, add a file with the next version.

mod migrate_schema_error;

use sqlx::PgPool;
use sqlx::migrate::Migrator;

pub use self::migrate_schema_error::MigrateSchemaError;

/// The table that holds the record of the applied migrations of the log
///
/// The migrations of `sqlx` use the table `_sqlx_migrations` by default. An
/// application that uses `sqlx` for its own migrations has that table. Each
/// side would then find versions in it that it does not know, and would stop.
/// Thus the log keeps its record in a table of its own.
const MIGRATIONS_TABLE: &str = "evan_migrations";

/// Applies the migrations of the log that the database does not have yet
///
/// The first call creates the tables `evan_events` and `evan_subscriptions`.
/// A later call applies only the migrations that a newer version of the crate
/// added. Thus it is safe to call the function at each start of the
/// application. Call it before the first append or read.
///
/// A migration can change the events that the database already holds. For
/// example, the migration that added the id of an event gave a random id to
/// each recorded event.
///
/// The function records each applied migration in the table
/// `evan_migrations`. It does not read or change `_sqlx_migrations`, the
/// table that `sqlx` uses for the migrations of an application.
///
/// While the function runs, it holds the advisory lock that `sqlx` takes for
/// migrations. Thus two processes that start at the same time apply each
/// migration one time.
///
/// # Errors
///
/// Returns a [`MigrateSchemaError`] if the database cannot be reached, or if
/// the database rejects a statement. For example, the user can have no
/// permission to create a table. It also returns an error if the record in
/// the database does not agree with the migrations of this version of the
/// crate.
///
/// # Examples
///
/// ```
/// use evan::Log;
/// use evan_postgres::{Store, migrate};
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), evan_postgres::MigrateSchemaError> {
/// migrate(&pool).await?;
/// let log = Log::new(Store::new(pool));
/// # Ok(())
/// # }
/// ```
pub async fn migrate(pool: &PgPool) -> Result<(), MigrateSchemaError> {
    migrator()
        .run(pool)
        .await
        .map_err(MigrateSchemaError::from_migrate_error)
}

/// Returns the embedded migrations of the log with the table of their record
fn migrator() -> Migrator {
    let mut migrator = sqlx::migrate!();
    migrator.dangerous_set_table_name(MIGRATIONS_TABLE);

    migrator
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::borrow::Cow;

    use evan::{Event, Log};
    use sqlx::migrate::{Migration, MigrationType, Migrator};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use sqlx::{PgPool, SqlStr};

    use super::{MigrateSchemaError, migrate};
    use crate::Store;
    use crate::join::{TestFuture, join_all};

    /// The number of connections that migrate at the same time
    const MIGRATORS: usize = 4;

    fn variant(error: &MigrateSchemaError) -> &'static str {
        match error {
            MigrateSchemaError::StoreUnavailable { .. } => "store unavailable",
            MigrateSchemaError::SchemaMismatched { .. } => "schema mismatched",
            MigrateSchemaError::StatementRejected { .. } => "statement rejected",
            MigrateSchemaError::StoreFailed { .. } => "store failed",
        }
    }

    fn migrator_of_the_application() -> Migrator {
        Migrator::with_migrations(vec![Migration::new(
            1,
            Cow::Borrowed("create accounts"),
            MigrationType::Simple,
            SqlStr::from_static("CREATE TABLE accounts (id BIGINT PRIMARY KEY)"),
            false,
        )])
    }

    async fn apply_first_migrations(pool: &PgPool, count: usize) {
        let first: Vec<Migration> = super::migrator().iter().take(count).cloned().collect();
        let mut migrator = Migrator::with_migrations(first);
        migrator.dangerous_set_table_name(super::MIGRATIONS_TABLE);

        migrator
            .run(pool)
            .await
            .expect("the first migrations should succeed");
    }

    async fn insert_event_without_id(pool: &PgPool) {
        sqlx::query("INSERT INTO evan_events (kind, payload) VALUES ('account.opened', '')")
            .execute(pool)
            .await
            .expect("the insert should succeed");
    }

    async fn different_ids(pool: &PgPool) -> i64 {
        sqlx::query_scalar::<_, i64>("SELECT count(DISTINCT id) FROM evan_events")
            .fetch_one(pool)
            .await
            .expect("the count should succeed")
    }

    async fn record_unknown_migration(pool: &PgPool) {
        sqlx::query(
            "INSERT INTO evan_migrations (version, description, success, checksum, \
             execution_time) VALUES (9999, 'unknown', TRUE, ''::bytea, 0)",
        )
        .execute(pool)
        .await
        .expect("the insert should succeed");
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_after_migrations_of_the_application_succeeds(pool: PgPool) {
        migrator_of_the_application()
            .run(&pool)
            .await
            .expect("the migrations of the application should succeed");

        let result = migrate(&pool).await;

        assert!(result.is_ok());
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_before_migrations_of_the_application_lets_them_succeed(pool: PgPool) {
        migrate(&pool).await.expect("migrate should succeed");

        let result = migrator_of_the_application().run(&pool).await;

        assert!(result.is_ok());
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_from_several_connections_succeeds_for_each(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let connections = u32::try_from(MIGRATORS).expect("the count should fit");
        let pool = pool_options
            .max_connections(connections)
            .connect_with(connect_options)
            .await
            .expect("the pool should connect");
        let migrations: Vec<TestFuture<'_, bool>> = (0..MIGRATORS)
            .map(|_| -> TestFuture<'_, bool> { Box::pin(async { migrate(&pool).await.is_ok() }) })
            .collect();

        let results = join_all(migrations).await;

        assert_eq!(results, [true; MIGRATORS]);
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_on_database_of_an_earlier_version_adds_the_table_of_subscriptions(
        pool: PgPool,
    ) {
        apply_first_migrations(&pool, 1).await;
        let log = Log::new(Store::new(pool.clone()));
        let mut subscription = log.subscribe("reader");

        migrate(&pool).await.expect("migrate should succeed");
        let next = subscription.next().await;

        assert!(next.is_ok());
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_on_database_with_events_gives_each_event_a_different_id(pool: PgPool) {
        apply_first_migrations(&pool, 2).await;
        insert_event_without_id(&pool).await;
        insert_event_without_id(&pool).await;

        migrate(&pool).await.expect("migrate should succeed");
        let ids = different_ids(&pool).await;

        assert_eq!(ids, 2);
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_on_empty_database_creates_the_table_of_events(pool: PgPool) {
        let log = Log::new(Store::new(pool.clone()));
        let event = Event::builder()
            .kind("account.opened")
            .payload(b"{}")
            .build();

        migrate(&pool).await.expect("migrate should succeed");
        let append = log.append(event).await;

        assert!(append.is_ok());
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_on_migrated_database_succeeds(pool: PgPool) {
        migrate(&pool).await.expect("migrate should succeed");

        let result = migrate(&pool).await;

        assert!(result.is_ok());
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_with_unknown_applied_migration_returns_schema_mismatched(pool: PgPool) {
        migrate(&pool).await.expect("migrate should succeed");
        record_unknown_migration(&pool).await;

        let error = migrate(&pool).await.expect_err("migrate should fail");

        assert_eq!(variant(&error), "schema mismatched");
    }
}
