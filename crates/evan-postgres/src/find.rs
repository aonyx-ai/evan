//! The search for one event of the log by its id
//!
//! A subscription and a selection read the events that a query selects. The
//! functions of this module read the one event that has a given id. The
//! table of events has a unique constraint on the id, so the index of that
//! constraint serves the read.
//!
//! The read takes no lock that stops an append, and it needs no
//! transaction, because it guards no decision. It returns an event as the store received it, and an event of
//! the log does not change.

use evan::{Event, EventId, FindEventError};
use sqlx::types::Uuid;
use sqlx::{PgConnection, PgPool};

use crate::database;
use crate::event_row::{EventRow, event_columns};

/// The statement that reads the event with an id
///
/// The id is unique in the table, so the statement returns one row or no
/// row.
const SELECT_EVENT: &str = concat!(
    "SELECT ",
    event_columns!(),
    " FROM evan_events WHERE id = $1"
);

/// Returns the event with an id, as the connection of the caller sees the
/// log now
///
/// The function does the work of [`Log::find`] on a connection of the
/// application. Use it when the application reads the log on a connection
/// that it has already. An example is the connection that a framework gives
/// to a request or to a job.
///
/// The function runs one statement, and it takes no lock that stops an
/// append. The connection needs no open transaction. In an open transaction,
/// the function also returns an event that the same transaction recorded
/// before the call. It returns no event of a different transaction that is
/// not committed.
///
/// `Ok(None)` tells that the connection sees no event with the id. The
/// event that the function returns is equal to the event that the log
/// recorded.
///
/// The function guards no decision. For a decision that depends on the
/// events of the log, use [`select_in_transaction`].
///
/// # Errors
///
/// Returns [`FindEventError::StoreUnavailable`] if the database cannot be
/// reached. Returns [`FindEventError::StoreFailed`] for each other fault.
/// The source is the error of `sqlx`.
///
/// If PostgreSQL rejected a statement in a transaction, it rejects each
/// later statement of that transaction. Roll the transaction back before you
/// use the connection again.
///
/// [`Log::find`]: evan::Log::find
/// [`select_in_transaction`]: crate::select_in_transaction()
///
/// # Examples
///
/// The example reads the event that a message from a different process
/// refers to. The message holds only the id of the event.
///
/// ```
/// use evan::EventId;
/// use evan_postgres::find_on_connection;
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let id: EventId = "67e55044-10b1-426f-9247-bb680e5fe0c8".parse()?;
///
/// let mut connection = pool.acquire().await?;
/// let Some(event) = find_on_connection(&mut connection, id).await? else {
///     return Ok(());
/// };
///
/// assert_eq!(event.id(), id);
/// # Ok(())
/// # }
/// ```
pub async fn find_on_connection(
    connection: &mut PgConnection,
    id: EventId,
) -> Result<Option<Event>, FindEventError> {
    read_event(connection, id)
        .await
        .map_err(database::find_error)
}

/// Returns the event with an id, as a connection of the pool sees the log
/// now
///
/// # Errors
///
/// Returns the error of the driver if the pool gives no connection, or if
/// the statement fails.
pub(crate) async fn find(pool: &PgPool, id: EventId) -> Result<Option<Event>, sqlx::Error> {
    let mut connection = pool.acquire().await?;

    read_event(&mut connection, id).await
}

/// Reads the event with an id on a connection
///
/// # Errors
///
/// Returns the error of the driver if the statement fails, or if the row
/// does not have the columns of an event.
async fn read_event(
    connection: &mut PgConnection,
    id: EventId,
) -> Result<Option<Event>, sqlx::Error> {
    let row = sqlx::query_as::<_, EventRow>(SELECT_EVENT)
        .bind(Uuid::from_bytes(id.to_bytes()))
        .fetch_optional(connection)
        .await?;

    Ok(row.map(|row| row.into_position_and_event().1))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{Event, EventId, FindEventError, Log, Metadata, Tag};
    use sqlx::PgPool;

    use super::find_on_connection;
    use crate::database;
    use crate::{Store, append_in_transaction, migrate};

    fn opened() -> Event {
        Event::builder()
            .kind("account.opened")
            .tags([Tag::new("account:123"), Tag::new("user:ada")])
            .payload(vec![0xff, 0x00])
            .build()
    }

    fn closed() -> Event {
        Event::builder()
            .kind("account.closed")
            .payload(Vec::new())
            .build()
    }

    fn variant(error: &FindEventError) -> &'static str {
        match error {
            FindEventError::StoreUnavailable { .. } => "store unavailable",
            FindEventError::StoreFailed { .. } => "store failed",
        }
    }

    fn sqlstate(error: &FindEventError) -> Option<String> {
        match error {
            FindEventError::StoreFailed { source } => database::sqlstate(source.as_ref()),
            FindEventError::StoreUnavailable { .. } => None,
        }
    }

    async fn migrated_log(pool: &PgPool) -> Log {
        migrate(pool).await.expect("migrate should succeed");

        Log::new(Store::new(pool.clone()))
    }

    async fn append(log: &Log, event: Event) {
        log.append(event).await.expect("append should succeed");
    }

    #[sqlx::test(migrations = false)]
    async fn find_of_event_with_a_time_of_minus_infinity_returns_store_failed(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .build();
        let id = event.id();
        append(&log, event).await;
        sqlx::query("UPDATE evan_events SET recorded_at = '-infinity'")
            .execute(&pool)
            .await
            .expect("the update should succeed");

        let error = log.find(id).await.expect_err("find should fail");

        assert_eq!(variant(&error), "store failed");
    }

    #[sqlx::test(migrations = false)]
    async fn find_of_event_with_an_infinite_time_returns_store_failed(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .build();
        let id = event.id();
        append(&log, event).await;
        sqlx::query("UPDATE evan_events SET recorded_at = 'infinity'")
            .execute(&pool)
            .await
            .expect("the update should succeed");

        let error = log.find(id).await.expect_err("find should fail");

        assert_eq!(variant(&error), "store failed");
    }

    #[sqlx::test(migrations = false)]
    async fn find_of_event_with_metadata_returns_the_same_bytes(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .metadata(vec![0xff, 0x00, 0x80, 0xc3])
            .build();
        let id = event.id();
        append(&log, event).await;

        let found = log.find(id).await.expect("find should succeed");

        assert_eq!(
            found.map(|event| event.metadata().clone()),
            Some(Metadata::new([0xff, 0x00, 0x80, 0xc3]))
        );
    }

    #[sqlx::test(migrations = false)]
    async fn find_of_recorded_event_returns_an_equal_event(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let opened = opened();
        append(&log, closed()).await;
        append(&log, opened.clone()).await;
        append(&log, closed()).await;

        let found = log.find(opened.id()).await.expect("find should succeed");

        assert_eq!(found, Some(opened));
    }

    #[sqlx::test(migrations = false)]
    async fn find_of_unknown_id_returns_none(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, opened()).await;

        let found = log
            .find(EventId::random())
            .await
            .expect("find should succeed");

        assert_eq!(found, None);
    }

    #[sqlx::test(migrations = false)]
    async fn find_on_connection_of_event_of_other_open_transaction_returns_none(pool: PgPool) {
        migrated_log(&pool).await;
        let opened = opened();
        let mut other = pool.begin().await.expect("the transaction should begin");
        append_in_transaction(&mut other, opened.clone())
            .await
            .expect("append_in_transaction should succeed");
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let found = find_on_connection(&mut connection, opened.id())
            .await
            .expect("find_on_connection should succeed");

        assert_eq!(found, None);
    }

    #[sqlx::test(migrations = false)]
    async fn find_on_connection_of_event_of_own_open_transaction_returns_the_event(pool: PgPool) {
        migrated_log(&pool).await;
        let opened = opened();
        let mut transaction = pool.begin().await.expect("the transaction should begin");
        append_in_transaction(&mut transaction, opened.clone())
            .await
            .expect("append_in_transaction should succeed");

        let found = find_on_connection(&mut transaction, opened.id())
            .await
            .expect("find_on_connection should succeed");

        assert_eq!(found, Some(opened));
    }

    #[sqlx::test(migrations = false)]
    async fn find_on_connection_of_recorded_event_returns_an_equal_event(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let opened = opened();
        append(&log, closed()).await;
        append(&log, opened.clone()).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let found = find_on_connection(&mut connection, opened.id())
            .await
            .expect("find_on_connection should succeed");

        assert_eq!(found, Some(opened));
    }

    #[sqlx::test(migrations = false)]
    async fn find_on_connection_of_unknown_id_returns_none(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, opened()).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let found = find_on_connection(&mut connection, EventId::random())
            .await
            .expect("find_on_connection should succeed");

        assert_eq!(found, None);
    }

    #[sqlx::test(migrations = false)]
    async fn find_on_connection_without_schema_returns_the_sqlstate_of_the_missing_table(
        pool: PgPool,
    ) {
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let error = find_on_connection(&mut connection, EventId::random())
            .await
            .expect_err("find_on_connection should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("42P01"));
    }

    #[sqlx::test(migrations = false)]
    async fn find_with_closed_pool_returns_store_unavailable(pool: PgPool) {
        let log = Log::new(Store::new(pool.clone()));
        pool.close().await;

        let error = log
            .find(EventId::random())
            .await
            .expect_err("find should fail");

        assert_eq!(variant(&error), "store unavailable");
    }
}
