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
/// The statements are the files of the migrations that [`migrate`] applies,
/// in the order of their versions. Thus the two functions create the same
/// tables. A test of [`migrate`] fails when a migration is added and this
/// constant does not hold its file.
///
/// [`migrate`]: crate::migrate()
pub(crate) const CREATE_TABLES: &str = concat!(
    include_str!("../../migrations/0001_create_log.sql"),
    include_str!("../../migrations/0002_add_recorded_at.sql"),
    include_str!("../../migrations/0003_add_metadata.sql"),
    include_str!("../../migrations/0004_require_recorded_at.sql"),
    include_str!("../../migrations/0005_record_positions_in_flight.sql"),
    include_str!("../../migrations/0006_guard_the_condition.sql"),
);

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
/// a migration of your tool. The README of the crate gives the statements
/// for each change. If the application does not need the events, you can
/// also create the database again.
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
        .execute(&mut *connection)
        .await
        .map_err(CreateTablesError::from_driver_error)?;
    crate::lock::apply_mode(connection)
        .await
        .map_err(CreateTablesError::from_driver_error)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{Event, Log, Metadata};
    use indoc::indoc;
    use sqlx::pool::PoolConnection;
    use sqlx::{PgPool, Postgres};

    use super::{CreateTablesError, create_tables};
    use crate::database;
    use crate::{Store, migrate};

    /// The statements that created the tables of Evan 0.3.0
    const CREATE_TABLES_OF_0_3_0: &str = include_str!("../../migrations/0001_create_log.sql");

    /// The statements that add the columns of Evan 0.4.0 to the tables of
    /// Evan 0.3.0, as the README gives them to an application
    ///
    /// The README puts an empty line between the statements of two files.
    const ADD_COLUMNS_OF_0_4_0: &str = concat!(
        include_str!("../../migrations/0002_add_recorded_at.sql"),
        "\n",
        include_str!("../../migrations/0003_add_metadata.sql"),
    );

    /// The statement that requires a time in each row, as the README gives it
    /// to an application
    const REQUIRE_TIME: &str = include_str!("../../migrations/0004_require_recorded_at.sql");

    /// The statements of the README in one migration of a framework, for
    /// tables whose rows all have a time
    ///
    /// The statements are the files of the migrations after the first one.
    const CHANGE_TABLES: &str = concat!(
        include_str!("../../migrations/0002_add_recorded_at.sql"),
        "\n",
        include_str!("../../migrations/0003_add_metadata.sql"),
        "\n",
        include_str!("../../migrations/0004_require_recorded_at.sql"),
    );

    /// The README of the crate
    const README: &str = include_str!("../../README.md");

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(b"{}").build()
    }

    async fn create_tables_of_0_3_0(pool: &PgPool) {
        sqlx::raw_sql(CREATE_TABLES_OF_0_3_0)
            .execute(pool)
            .await
            .expect("the tables of 0.3.0 should be created");
    }

    /// Returns a log on empty tables that Evan 0.3.0 created, after the
    /// statements of the README
    async fn changed_log_of_0_3_0(pool: &PgPool) -> Log {
        create_tables_of_0_3_0(pool).await;
        sqlx::raw_sql(CHANGE_TABLES)
            .execute(pool)
            .await
            .expect("the statements of the README should succeed");

        Log::new(Store::new(pool.clone()))
    }

    /// Returns a log on tables that Evan 0.4.0 changed, after the statements
    /// of the README, and an event that Evan 0.3.0 recorded
    ///
    /// The application gave the event a time before the statements of the
    /// README, as the README tells it to.
    async fn changed_log_of_0_4_0(pool: &PgPool) -> (Log, Event) {
        create_tables_of_0_3_0(pool).await;
        let old = event("account.opened");
        database::insert_of_0_3_0(pool, &old)
            .await
            .expect("the insert of 0.3.0 should succeed");
        sqlx::raw_sql(ADD_COLUMNS_OF_0_4_0)
            .execute(pool)
            .await
            .expect("the statements of 0.4.0 should succeed");
        database::give_each_event_a_time(pool)
            .await
            .expect("the update should succeed");
        sqlx::raw_sql(CHANGE_TABLES)
            .execute(pool)
            .await
            .expect("the statements of the README should succeed");

        (Log::new(Store::new(pool.clone())), old)
    }

    /// Creates the tables of Evan 0.3.0 with an event that Evan 0.3.0
    /// recorded
    async fn tables_of_0_3_0_with_an_event(pool: &PgPool) {
        create_tables_of_0_3_0(pool).await;
        database::insert_of_0_3_0(pool, &event("account.opened"))
            .await
            .expect("the insert of 0.3.0 should succeed");
    }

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
                'column %s.%s %s collation %s not null %s identity %s default %s',
                class.relname,
                attribute.attname,
                format_type(attribute.atttypid, attribute.atttypmod),
                attribute.attcollation::regcollation,
                attribute.attnotnull,
                attribute.attidentity,
                pg_get_expr(preset.adbin, preset.adrelid)
            )
            FROM pg_attribute AS attribute
            JOIN pg_class AS class ON class.oid = attribute.attrelid
            LEFT JOIN pg_attrdef AS preset
                ON preset.adrelid = attribute.attrelid AND preset.adnum = attribute.attnum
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
    async fn change_tables_on_tables_of_0_3_0_gives_an_insert_of_0_3_0_a_time_of_the_database(
        pool: PgPool,
    ) {
        let log = changed_log_of_0_3_0(&pool).await;
        let closed = event("account.closed");
        let before = database::clock(&pool)
            .await
            .expect("the clock should be read");

        database::insert_of_0_3_0(&pool, &closed)
            .await
            .expect("the insert of 0.3.0 should succeed");
        let after = database::clock(&pool)
            .await
            .expect("the clock should be read");
        let recorded_at = log
            .find(closed.id())
            .await
            .expect("find should succeed")
            .map(|event| event.recorded_at());

        assert!(recorded_at.is_some_and(|time| (before..=after).contains(&time)));
    }

    #[sqlx::test(migrations = false)]
    async fn change_tables_on_tables_of_0_3_0_gives_an_insert_of_0_3_0_empty_metadata(
        pool: PgPool,
    ) {
        let log = changed_log_of_0_3_0(&pool).await;
        let closed = event("account.closed");

        database::insert_of_0_3_0(&pool, &closed)
            .await
            .expect("the insert of 0.3.0 should succeed");
        let found = log.find(closed.id()).await.expect("find should succeed");

        assert_eq!(
            found.map(|event| event.metadata().clone()),
            Some(Metadata::default())
        );
    }

    #[sqlx::test(migrations = false)]
    async fn change_tables_on_tables_of_0_3_0_rejects_an_insert_of_an_empty_time(pool: PgPool) {
        changed_log_of_0_3_0(&pool).await;

        let error = database::insert_without_a_time(&pool)
            .await
            .expect_err("the insert should fail");

        assert_eq!(database::sqlstate(&error).as_deref(), Some("23502"));
    }

    #[sqlx::test(migrations = false)]
    async fn change_tables_on_tables_of_0_3_0_with_an_event_keeps_the_rows(pool: PgPool) {
        tables_of_0_3_0_with_an_event(&pool).await;
        let rows = database::rows_of_events(&pool)
            .await
            .expect("the rows should be read");

        let _error = sqlx::raw_sql(CHANGE_TABLES)
            .execute(&pool)
            .await
            .expect_err("the statements of the README should fail");
        let kept = database::rows_of_events(&pool)
            .await
            .expect("the rows should be read");

        assert_eq!(kept, rows);
    }

    #[sqlx::test(migrations = false)]
    async fn change_tables_on_tables_of_0_3_0_with_an_event_returns_the_sqlstate_of_the_empty_time(
        pool: PgPool,
    ) {
        tables_of_0_3_0_with_an_event(&pool).await;

        let error = sqlx::raw_sql(CHANGE_TABLES)
            .execute(&pool)
            .await
            .expect_err("the statements of the README should fail");

        assert_eq!(database::sqlstate(&error).as_deref(), Some("23502"));
    }

    #[sqlx::test(migrations = false)]
    async fn change_tables_on_tables_of_0_4_0_keeps_an_old_event_with_empty_metadata(pool: PgPool) {
        let (log, old) = changed_log_of_0_4_0(&pool).await;

        let found = log.find(old.id()).await.expect("find should succeed");

        assert_eq!(
            found.map(|event| event.metadata().clone()),
            Some(Metadata::default())
        );
    }

    #[sqlx::test(migrations = false)]
    async fn change_tables_on_tables_of_this_version_succeeds(pool: PgPool) {
        create_tables_and_commit(&pool).await;

        let changed = sqlx::raw_sql(CHANGE_TABLES).execute(&pool).await;

        assert!(changed.is_ok());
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

    #[test]
    fn readme_gives_the_statement_that_requires_a_time() {
        let statement = REQUIRE_TIME.trim();

        assert!(README.contains(statement));
    }

    #[test]
    fn readme_gives_the_statements_that_add_the_columns() {
        let statements = ADD_COLUMNS_OF_0_4_0.trim();

        assert!(README.contains(statements));
    }
}
