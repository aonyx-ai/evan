//! The creation of the tables of the log on a connection of the application
//!
//! [`migrate`] applies the migrations of the log, and it keeps a record of
//! them in the database. An application can instead keep the record of its
//! full schema with a tool of its own, such as the migrations of a
//! framework. The function of this module is for that application. It runs
//! the statements that create the tables, and it keeps no record.
//!
//! [`migrate`]: crate::migrate()

mod create_tables_error;

use sqlx::PgConnection;

pub use self::create_tables_error::CreateTablesError;

/// The statements that create the tables of the log
///
/// The file is also the one migration that [`migrate`] applies. Thus the two
/// functions create the same tables. A test of [`migrate`] fails when a
/// second migration is added, because [`create_tables`] would not apply it.
///
/// [`migrate`]: crate::migrate()
pub(crate) const CREATE_TABLES: &str = include_str!("../../migrations/0001_create_log.sql");

/// Creates the tables of the log on a connection of the caller
///
/// The function is for an application that keeps the record of its schema
/// with a tool of its own. An example is the migrations of a framework. A
/// migration of that tool calls the function one time. The tool then records
/// the migration, and the tables of the log are a part of the schema that
/// the tool manages.
///
/// The function creates the same tables and indexes as [`migrate`], but it
/// keeps no record. It does not create the table `evan_migrations`. Thus a
/// second call fails, because the tables exist.
///
/// Use only one of the two functions for a database. Each function fails for
/// a database whose tables the other function created.
///
/// # The Transaction of the Caller
///
/// The function does not commit. If the connection has an open transaction,
/// the database keeps the tables when the caller commits. If the caller
/// rolls the transaction back, the database contains none of the tables.
/// Thus a tool can create the tables and record its migration together, or
/// not at all.
///
/// On a connection without a transaction, PostgreSQL runs the statements as
/// one unit, and it commits them at the end.
///
/// # Changes to the Schema
///
/// The crate does not keep the schema stable yet. A new version of the crate
/// can create different tables. The function does not change the tables that
/// an earlier version created. To keep the events, change those tables with
/// a migration of your tool. If the application does not need the events,
/// you can also create the database again.
///
/// # Errors
///
/// Returns [`CreateTablesError::StoreUnavailable`] if the database cannot be
/// reached. Returns [`CreateTablesError::StatementRejected`] if the database
/// rejects a statement. For example, a table of the log already exists, and
/// the source then has the SQLSTATE code `42P07`. The user of the connection
/// can also have no permission to create a table. Returns
/// [`CreateTablesError::StoreFailed`] for each other fault.
///
/// After a rejected statement, the database contains none of the tables of
/// this call. If the connection has an open transaction, PostgreSQL then
/// rejects each later statement of that transaction. Roll the transaction
/// back before you use the connection again.
///
/// [`migrate`]: crate::migrate()
///
/// # Examples
///
/// ```
/// use evan_postgres::create_tables;
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let mut transaction = pool.begin().await?;
///
/// create_tables(&mut transaction).await?;
/// sqlx::query("INSERT INTO applied_migrations (name) VALUES ('create_the_log')")
///     .execute(&mut *transaction)
///     .await?;
///
/// transaction.commit().await?;
/// # Ok(())
/// # }
/// ```
pub async fn create_tables(connection: &mut PgConnection) -> Result<(), CreateTablesError> {
    sqlx::raw_sql(CREATE_TABLES)
        .execute(connection)
        .await
        .map_err(CreateTablesError::from_driver_error)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{Event, Log};
    use indoc::indoc;
    use sqlx::pool::PoolConnection;
    use sqlx::{PgPool, Postgres};

    use super::{CreateTablesError, create_tables};
    use crate::database;
    use crate::{Store, migrate};

    fn variant(error: &CreateTablesError) -> &'static str {
        match error {
            CreateTablesError::StoreUnavailable { .. } => "store unavailable",
            CreateTablesError::StatementRejected { .. } => "statement rejected",
            CreateTablesError::StoreFailed { .. } => "store failed",
        }
    }

    fn sqlstate(error: &CreateTablesError) -> Option<String> {
        match error {
            CreateTablesError::StatementRejected { source } => database::sqlstate(source.as_ref()),
            CreateTablesError::StoreUnavailable { .. } | CreateTablesError::StoreFailed { .. } => {
                None
            }
        }
    }

    async fn create_tables_and_commit(pool: &PgPool) {
        let mut transaction = pool.begin().await.expect("the transaction should begin");
        create_tables(&mut transaction)
            .await
            .expect("create_tables should succeed");
        transaction
            .commit()
            .await
            .expect("the commit should succeed");
    }

    /// Returns a connection that has no open transaction
    async fn connection(pool: &PgPool) -> PoolConnection<Postgres> {
        pool.acquire()
            .await
            .expect("the connection should be acquired")
    }

    /// Returns each column, each constraint, and each index of the tables of
    /// the log as one line of text
    async fn description_of_tables(pool: &PgPool) -> Vec<String> {
        sqlx::query_scalar::<_, String>(indoc! {"
            SELECT format(
                'column %s.%s %s collation %s not null %s identity %s',
                class.relname,
                attribute.attname,
                format_type(attribute.atttypid, attribute.atttypmod),
                attribute.attcollation::regcollation,
                attribute.attnotnull,
                attribute.attidentity
            )
            FROM pg_attribute AS attribute
            JOIN pg_class AS class ON class.oid = attribute.attrelid
            WHERE class.relname IN ('evan_events', 'evan_subscriptions')
                AND attribute.attnum > 0
                AND NOT attribute.attisdropped
            UNION ALL
            SELECT format(
                'constraint %s.%s %s',
                class.relname,
                entry.conname,
                pg_get_constraintdef(entry.oid)
            )
            FROM pg_constraint AS entry
            JOIN pg_class AS class ON class.oid = entry.conrelid
            WHERE class.relname IN ('evan_events', 'evan_subscriptions')
            UNION ALL
            SELECT format('index %s', indexdef)
            FROM pg_indexes
            WHERE tablename IN ('evan_events', 'evan_subscriptions')
            ORDER BY 1
        "})
        .fetch_all(pool)
        .await
        .expect("the query should succeed")
    }

    async fn drop_tables(pool: &PgPool) {
        sqlx::query("DROP TABLE evan_events, evan_subscriptions")
            .execute(pool)
            .await
            .expect("the tables should be dropped");
    }

    async fn table_exists(pool: &PgPool, table: &str) -> bool {
        sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(table)
            .fetch_one(pool)
            .await
            .expect("the query should succeed")
    }

    #[sqlx::test(migrations = false)]
    async fn create_tables_creates_the_same_tables_as_migrate(pool: PgPool) {
        migrate(&pool).await.expect("migrate should succeed");
        let migrated = description_of_tables(&pool).await;
        drop_tables(&pool).await;
        let mut connection = connection(&pool).await;

        create_tables(&mut connection)
            .await
            .expect("create_tables should succeed");
        let created = description_of_tables(&pool).await;

        assert_eq!(created, migrated);
    }

    #[sqlx::test(migrations = false)]
    async fn create_tables_keeps_no_record_of_migrations(pool: PgPool) {
        create_tables_and_commit(&pool).await;

        let record_exists = table_exists(&pool, "evan_migrations").await;

        assert!(!record_exists);
    }

    #[sqlx::test(migrations = false)]
    async fn create_tables_on_migrated_database_returns_statement_rejected(pool: PgPool) {
        migrate(&pool).await.expect("migrate should succeed");
        let mut connection = connection(&pool).await;

        let error = create_tables(&mut connection)
            .await
            .expect_err("create_tables should fail");

        assert_eq!(variant(&error), "statement rejected");
    }

    #[sqlx::test(migrations = false)]
    async fn create_tables_on_migrated_database_returns_the_sqlstate_of_the_existing_table(
        pool: PgPool,
    ) {
        migrate(&pool).await.expect("migrate should succeed");
        let mut connection = connection(&pool).await;

        let error = create_tables(&mut connection)
            .await
            .expect_err("create_tables should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("42P07"));
    }

    #[sqlx::test(migrations = false)]
    async fn create_tables_with_commit_lets_the_log_record_an_event(pool: PgPool) {
        let log = Log::new(Store::new(pool.clone()));
        let event = Event::builder()
            .kind("account.opened")
            .payload(b"{}")
            .build();

        create_tables_and_commit(&pool).await;
        let append = log.append(event).await;

        assert!(append.is_ok());
    }

    #[sqlx::test(migrations = false)]
    async fn create_tables_with_rollback_creates_no_table(pool: PgPool) {
        let mut transaction = pool.begin().await.expect("the transaction should begin");

        create_tables(&mut transaction)
            .await
            .expect("create_tables should succeed");
        transaction
            .rollback()
            .await
            .expect("the rollback should succeed");

        assert!(!table_exists(&pool, "evan_events").await);
    }

    #[sqlx::test(migrations = false)]
    async fn create_tables_without_transaction_and_with_existing_table_creates_no_table(
        pool: PgPool,
    ) {
        sqlx::query("CREATE TABLE evan_subscriptions (name TEXT)")
            .execute(&pool)
            .await
            .expect("the table should be created");
        let mut connection = connection(&pool).await;

        create_tables(&mut connection)
            .await
            .expect_err("create_tables should fail");

        assert!(!table_exists(&pool, "evan_events").await);
    }
}
