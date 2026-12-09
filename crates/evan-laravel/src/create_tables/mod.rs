//! The creation of the tables of the log in a migration of Laravel
//!
//! Laravel records the migrations of the application, so the crate keeps no
//! record of its own. The statements create the same tables as the
//! migrations of `evan-postgres`, so the two crates read and write the same
//! tables.

mod create_tables_error;

use indoc::indoc;
use laravel::db::Transaction;

pub use self::create_tables_error::CreateTablesError;

/// The statements that create the tables of the log and their indexes
const CREATE_TABLES: &str = indoc! {r#"
    CREATE TABLE evan_events (
        position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        id UUID NOT NULL CONSTRAINT evan_events_id_key UNIQUE,
        kind TEXT COLLATE "C" NOT NULL,
        tags TEXT[] COLLATE "C" NOT NULL,
        payload BYTEA NOT NULL,
        recorded_at TIMESTAMPTZ DEFAULT clock_timestamp(),
        metadata BYTEA NOT NULL DEFAULT ''
    );

    CREATE INDEX evan_events_kind_position_idx ON evan_events (kind, position);

    CREATE INDEX evan_events_tags_idx ON evan_events USING GIN (tags);

    CREATE TABLE evan_subscriptions (
        name TEXT COLLATE "C" PRIMARY KEY,
        position BIGINT NOT NULL
    );
"#};

/// Creates the tables of the log in a transaction of a migration
///
/// Call the function one time, in the migration of Laravel that adds the
/// log. The tables then commit together with the record of the migration.
/// The function creates the tables `evan_events` and `evan_subscriptions`.
/// It keeps no record of its own, so a second call fails, because the tables
/// exist.
///
/// The tables are the same as the tables that `evan-postgres` creates. A
/// database whose tables `evan-postgres` created can thus change to this
/// crate without a new table.
///
/// # Errors
///
/// Returns [`CreateTablesError::StoreUnavailable`] if the database cannot be
/// reached. Returns [`CreateTablesError::StoreFailed`] for each other fault,
/// such as a table that exists already. If PostgreSQL rejected a statement,
/// it rejects each later statement of the transaction. Laravel then rolls
/// back the migration.
///
/// # Examples
///
/// ```no_run
/// use laravel::db::Transaction;
///
/// pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
///     evan_laravel::create_tables(tx).await?;
///     Ok(())
/// }
/// ```
pub async fn create_tables(transaction: &mut Transaction<'_>) -> Result<(), CreateTablesError> {
    transaction
        .query(CREATE_TABLES)
        .unprepared()
        .await
        .map_err(CreateTablesError::from_driver)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::{CreateTablesError, create_tables};
    use crate::testing::TestDatabase;

    #[tokio::test]
    async fn create_tables_with_existing_tables_returns_store_failed() {
        let database = TestDatabase::new().await;
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");

        let error = create_tables(&mut transaction)
            .await
            .expect_err("the second creation should fail");

        assert!(matches!(error, CreateTablesError::StoreFailed { .. }));
    }
}
