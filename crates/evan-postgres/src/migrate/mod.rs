//! The migrations that create and change the schema of the log
//!
//! Each migration is an SQL file in the `migrations` directory of the crate.
//! The crate embeds the files when it compiles, so an application needs no
//! file at run time. The migrations of `sqlx` apply them in the order of
//! their versions and record each applied version.
//!
//! The record holds a checksum of each applied file. Each change to a file
//! changes its checksum, also a change to a comment. A database that has the
//! file then does not agree with the crate. Thus do not change a file that a
//! database must keep. To change the schema of such a database, add a file
//! with the next version.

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
/// A later call compares the record of the database with the migrations of
/// the crate. Then it applies each migration that the database does not have
/// yet. Thus the application can call the function at each start. Call it
/// before the first append or read.
///
/// The function records each applied migration in the table
/// `evan_migrations`. It does not read or change `_sqlx_migrations`, the
/// table that `sqlx` uses for the migrations of an application.
///
/// While the function runs, it holds the advisory lock that `sqlx` takes for
/// migrations. Thus two processes that start at the same time apply each
/// migration one time.
///
/// Do not call the function for a database whose tables [`create_tables`]
/// created. That database has no record of the migrations, so the function
/// tries to create the tables again, and PostgreSQL rejects the statement.
///
/// # Changes to the Schema
///
/// The crate does not keep the schema stable yet. A new version of the crate
/// can change the tables. The function then returns
/// [`MigrateSchemaError::SchemaMismatched`] for a database that an earlier
/// version created. If the application does not need the events of that
/// database, create the database again. If it needs them, plan how to move
/// them before you change the version of the crate.
///
/// # Errors
///
/// Returns [`MigrateSchemaError::StoreUnavailable`] if the database cannot
/// be reached. Returns [`MigrateSchemaError::StatementRejected`] if the
/// database rejects a statement. For example, the user can have no
/// permission to create a table. Returns
/// [`MigrateSchemaError::SchemaMismatched`] if the record in the database
/// does not agree with the migrations of this version of the crate. Returns
/// [`MigrateSchemaError::StoreFailed`] for each other fault.
///
/// The migrations of `sqlx` take a session-level advisory lock, and they
/// release it only after a success. Thus after an error, the connection of
/// the function can keep the lock, and the pool keeps this connection. A
/// later call on a different connection then waits and does not return.
///
/// After an error, correct the cause and close the pool. PostgreSQL releases
/// the lock when the connection closes. Then call the function with a new
/// pool. If the pool gave no connection, the function took no lock, and a
/// second call with the same pool is safe.
///
/// [`create_tables`]: crate::create_tables()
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
    use indoc::indoc;
    use sqlx::migrate::{Migration, MigrationType, Migrator};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use sqlx::{PgPool, SqlStr};

    use super::migrator;
    use super::{MigrateSchemaError, migrate};
    use crate::create_tables::CREATE_TABLES;
    use crate::join::{TestFuture, join_all};
    use crate::{Store, create_tables};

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
            SqlStr::from_static(indoc! {"
                CREATE TABLE accounts (
                    id BIGINT PRIMARY KEY
                )
            "}),
            false,
        )])
    }

    async fn columns_with_byte_order(pool: &PgPool) -> Vec<String> {
        sqlx::query_scalar::<_, String>(indoc! {"
            SELECT attribute.attname::TEXT
            FROM pg_attribute AS attribute
            JOIN pg_class AS class ON class.oid = attribute.attrelid
            JOIN pg_collation AS ordering ON ordering.oid = attribute.attcollation
            WHERE class.relname IN ('evan_events', 'evan_subscriptions') AND ordering.collname = 'C'
            ORDER BY attribute.attname
        "})
        .fetch_all(pool)
        .await
        .expect("the query should succeed")
    }

    /// Returns each index of the table of events as its name, its access
    /// method, and its columns in the order of the key
    async fn indexes_of_events(pool: &PgPool) -> Vec<String> {
        sqlx::query_scalar::<_, String>(indoc! {"
            SELECT format(
                '%s %s (%s)',
                index_class.relname,
                method.amname,
                string_agg(attribute.attname, ', ' ORDER BY key.ordinality)
            )
            FROM pg_index AS entry
            JOIN pg_class AS index_class ON index_class.oid = entry.indexrelid
            JOIN pg_class AS table_class ON table_class.oid = entry.indrelid
            JOIN pg_am AS method ON method.oid = index_class.relam
            CROSS JOIN LATERAL unnest(entry.indkey) WITH ORDINALITY AS key (attnum, ordinality)
            JOIN pg_attribute AS attribute
                ON attribute.attrelid = table_class.oid AND attribute.attnum = key.attnum
            WHERE table_class.relname = 'evan_events'
            GROUP BY index_class.relname, method.amname
            ORDER BY index_class.relname
        "})
        .fetch_all(pool)
        .await
        .expect("the query should succeed")
    }

    async fn record_unknown_migration(pool: &PgPool) {
        sqlx::query(indoc! {"
            INSERT INTO evan_migrations (version, description, success, checksum, execution_time)
            VALUES (9999, 'unknown', TRUE, ''::BYTEA, 0)
        "})
        .execute(pool)
        .await
        .expect("the insert should succeed");
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_after_create_tables_returns_statement_rejected(pool: PgPool) {
        let mut connection = pool
            .acquire()
            .await
            .expect("the connection should be acquired");
        create_tables(&mut connection)
            .await
            .expect("create_tables should succeed");

        let error = migrate(&pool).await.expect_err("migrate should fail");

        assert_eq!(variant(&error), "statement rejected");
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
    async fn migrate_creates_an_index_for_the_kinds_and_for_the_tags(pool: PgPool) {
        migrate(&pool).await.expect("migrate should succeed");

        let indexes = indexes_of_events(&pool).await;

        assert_eq!(
            indexes,
            [
                "evan_events_id_key btree (id)",
                "evan_events_kind_position_idx btree (kind, position)",
                "evan_events_pkey btree (position)",
                "evan_events_tags_idx gin (tags)",
            ]
        );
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
    async fn migrate_gives_each_column_of_names_the_byte_order(pool: PgPool) {
        migrate(&pool).await.expect("migrate should succeed");

        let columns = columns_with_byte_order(&pool).await;

        assert_eq!(columns, ["kind", "name", "tags"]);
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

    /// Fails when a migration is added, because `create_tables` would not
    /// apply it
    ///
    /// A database that `create_tables` created then lacks the change. Decide
    /// how such a database gets the change before this test passes again.
    #[test]
    fn migrator_returns_only_the_statements_of_create_tables() {
        let migrator = migrator();

        let statements: Vec<&str> = migrator
            .iter()
            .map(|migration| migration.sql.as_str())
            .collect();

        assert_eq!(statements, [CREATE_TABLES]);
    }
}
