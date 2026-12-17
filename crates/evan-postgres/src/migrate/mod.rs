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

use sqlx::migrate::{Migrate, MigrateError, Migrator};
use sqlx::{PgConnection, PgPool};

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
/// The function takes one connection from the pool, and it closes this
/// connection at its end. Thus the lock never stays in the pool, also when
/// the function fails or when the caller drops its future. The pool opens a
/// new connection when it needs one.
///
/// Do not call the function for a database whose tables [`create_tables`]
/// created. That database has no record of the migrations, so the function
/// tries to create the tables again, and PostgreSQL rejects the statement.
///
/// # Changes to the Schema
///
/// The crate does not keep the schema stable yet. A new version of the crate
/// can change the tables. If the new version adds a migration, the function
/// applies it to a database that an earlier version created. The database
/// keeps its events.
///
/// If the new version changes a migration that the database has already, the
/// function returns [`MigrateSchemaError::SchemaMismatched`]. It returns the
/// same error if the database has a migration that this version does not
/// know. If the application does not need the events of that database,
/// create the database again. If it needs them, plan how to move them before
/// you change the version of the crate.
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
/// The function releases the lock of the migrations before it returns an
/// error. Thus a second call is safe after each error. Correct the cause of
/// the error first, because the second call starts the same work again.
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
    let mut connection = pool
        .acquire()
        .await
        .map_err(MigrateError::from)
        .map_err(MigrateSchemaError::from_migrate_error)?;
    connection.close_on_drop();

    let Err(error) = migrator().run(&mut *connection).await else {
        if crate::one_statement::variant() == crate::one_statement::Variant::Function {
            sqlx::raw_sql(crate::one_statement::CREATE_FUNCTION)
                .execute(&mut *connection)
                .await
                .map_err(MigrateError::from)
                .map_err(MigrateSchemaError::from_migrate_error)?;
        }
        return Ok(());
    };
    release_lock(&mut connection).await;

    Err(MigrateSchemaError::from_migrate_error(error))
}

/// Releases the lock of the migrations after a migration failed
///
/// The migrations of `sqlx` take a session-level advisory lock, and they
/// release it only after a success. Without this function, the lock stays
/// until the connection closes, and each other migration waits for it.
///
/// The function ignores an error of the release. The connection is then
/// broken, and PostgreSQL releases the lock when the connection closes.
async fn release_lock(connection: &mut PgConnection) {
    connection.unlock().await.ok();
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

    use evan::{Event, Log, Metadata};
    use indoc::indoc;
    use sqlx::migrate::{Migration, MigrationType, Migrator};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use sqlx::{PgPool, SqlStr};

    use super::{MIGRATIONS_TABLE, MigrateSchemaError, migrate, migrator};
    use crate::create_tables::CREATE_TABLES;
    use crate::database;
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

    /// Returns the migrator of an earlier version, which has the first
    /// migrations of this version
    ///
    /// Evan 0.3.0 has one migration, and Evan 0.4.0 has three.
    fn migrator_of_an_earlier_version(migrations: usize) -> Migrator {
        let migrations: Vec<Migration> = migrator().iter().take(migrations).cloned().collect();
        let mut migrator = Migrator::with_migrations(migrations);
        migrator.dangerous_set_table_name(MIGRATIONS_TABLE);

        migrator
    }

    /// Creates a database with the migration of Evan 0.3.0, and returns an
    /// event that Evan 0.3.0 recorded
    async fn database_of_0_3_0_with_an_event(pool: &PgPool) -> Event {
        migrator_of_an_earlier_version(1)
            .run(pool)
            .await
            .expect("the migration of 0.3.0 should succeed");
        let old = Event::builder()
            .kind("account.opened")
            .payload(b"{}")
            .build();
        database::insert_of_0_3_0(pool, &old)
            .await
            .expect("the insert of 0.3.0 should succeed");

        old
    }

    /// Creates a database that Evan 0.4.0 migrated, with an event that Evan
    /// 0.3.0 recorded and that has no time
    async fn database_of_0_4_0_with_an_event_without_a_time(pool: &PgPool) {
        database_of_0_3_0_with_an_event(pool).await;
        migrator_of_an_earlier_version(3)
            .run(pool)
            .await
            .expect("the migrations of 0.4.0 should succeed");
    }

    /// Returns a log on a database that Evan 0.3.0 migrated, and an event
    /// that Evan 0.3.0 recorded before the migrations of this version
    ///
    /// The first call of `migrate` fails, because the event has no time. The
    /// application then gives the event a time and calls `migrate` again.
    async fn migrated_log_of_0_3_0(pool: &PgPool) -> (Log, Event) {
        let old = database_of_0_3_0_with_an_event(pool).await;
        let _error = migrate(pool).await.expect_err("migrate should fail");
        database::give_each_event_a_time(pool)
            .await
            .expect("the update should succeed");
        migrate(pool).await.expect("migrate should succeed");

        (Log::new(Store::new(pool.clone())), old)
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

    /// Returns the number of advisory locks that the connections to the
    /// database of the pool hold
    async fn held_advisory_locks(pool: &PgPool) -> i64 {
        sqlx::query_scalar::<_, i64>(indoc! {"
            SELECT count(*)
            FROM pg_locks AS held
            JOIN pg_database AS current ON current.oid = held.database
            WHERE held.locktype = 'advisory' AND current.datname = current_database()
        "})
        .fetch_one(pool)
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
    async fn migrate_after_create_tables_releases_the_lock_of_the_migrations(pool: PgPool) {
        let mut connection = pool
            .acquire()
            .await
            .expect("the connection should be acquired");
        create_tables(&mut connection)
            .await
            .expect("create_tables should succeed");
        drop(connection);

        let _error = migrate(&pool).await.expect_err("migrate should fail");
        let locks = held_advisory_locks(&pool).await;

        assert_eq!(locks, 0);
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
    async fn migrate_on_a_database_of_0_3_0_keeps_an_old_event_with_empty_metadata(pool: PgPool) {
        let (log, old) = migrated_log_of_0_3_0(&pool).await;

        let found = log.find(old.id()).await.expect("find should succeed");

        assert_eq!(
            found.map(|event| event.metadata().clone()),
            Some(Metadata::default())
        );
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_on_a_database_of_0_4_0_with_an_event_without_a_time_keeps_the_rows(
        pool: PgPool,
    ) {
        database_of_0_4_0_with_an_event_without_a_time(&pool).await;
        let rows = database::rows_of_events(&pool)
            .await
            .expect("the rows should be read");

        let _error = migrate(&pool).await.expect_err("migrate should fail");
        let kept = database::rows_of_events(&pool)
            .await
            .expect("the rows should be read");

        assert_eq!(kept, rows);
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_on_a_database_of_0_4_0_with_an_event_without_a_time_returns_statement_rejected(
        pool: PgPool,
    ) {
        database_of_0_4_0_with_an_event_without_a_time(&pool).await;

        let error = migrate(&pool).await.expect_err("migrate should fail");

        assert_eq!(variant(&error), "statement rejected");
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
    async fn migrate_with_unknown_applied_migration_releases_the_lock_of_the_migrations(
        pool: PgPool,
    ) {
        migrate(&pool).await.expect("migrate should succeed");
        record_unknown_migration(&pool).await;

        let _error = migrate(&pool).await.expect_err("migrate should fail");
        let locks = held_advisory_locks(&pool).await;

        assert_eq!(locks, 0);
    }

    #[sqlx::test(migrations = false)]
    async fn migrate_with_unknown_applied_migration_returns_schema_mismatched(pool: PgPool) {
        migrate(&pool).await.expect("migrate should succeed");
        record_unknown_migration(&pool).await;

        let error = migrate(&pool).await.expect_err("migrate should fail");

        assert_eq!(variant(&error), "schema mismatched");
    }

    /// Fails when a migration is added that `create_tables` does not run
    ///
    /// A database that `create_tables` creates then lacks the change. Add
    /// the file of the migration to the statements of `create_tables`. Then
    /// give the statements of the file in the README, for an application
    /// that created its tables with an earlier version.
    #[test]
    fn migrator_returns_the_statements_of_create_tables() {
        let migrator = migrator();

        let statements: String = migrator
            .iter()
            .map(|migration| migration.sql.as_str())
            .collect();

        assert_eq!(statements, CREATE_TABLES);
    }
}
