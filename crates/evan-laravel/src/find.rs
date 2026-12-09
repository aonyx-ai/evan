//! The search for an event of the log by its id

use evan::{EventId, FindEventError, RecordedEvent};
use laravel::Result;
use laravel::db::{Connection, Transaction};
use uuid::Uuid;

use crate::database;
use crate::event_row::{EventRow, event_columns};

/// The statement that reads the event with an id
const SELECT_EVENT: &str = concat!(
    "SELECT ",
    event_columns!(),
    " FROM evan_events WHERE id = $1"
);

/// Returns the event with an id, in a transaction of the application
///
/// The function reads the log as the transaction sees it. Thus it finds an
/// event that the same transaction recorded and did not commit yet. It does
/// not take the lock of the log, and it changes nothing.
///
/// Returns `None` if the log holds no event with the id.
///
/// # Errors
///
/// Returns [`FindEventError::StoreUnavailable`] if the database cannot be
/// reached. Returns [`FindEventError::StoreFailed`] for each other fault. The
/// source is then the error of Laravel.
///
/// # Examples
///
/// ```no_run
/// use evan::{EventId, FindEventError, RecordedEvent};
/// use evan_laravel::find_in_transaction;
/// use laravel::db::Transaction;
///
/// async fn find(
///     transaction: &mut Transaction<'_>,
///     id: EventId,
/// ) -> Result<Option<RecordedEvent>, FindEventError> {
///     find_in_transaction(transaction, id).await
/// }
/// ```
pub async fn find_in_transaction(
    transaction: &mut Transaction<'_>,
    id: EventId,
) -> Result<Option<RecordedEvent>, FindEventError> {
    transaction
        .query(SELECT_EVENT)
        .bind(Uuid::from_bytes(id.to_bytes()))
        .select_one_as::<EventRow>()
        .await
        .map(into_event)
        .map_err(database::find_error)
}

/// Returns the event with an id on a connection, outside a transaction
///
/// # Errors
///
/// Returns the error of the database if the statement fails.
pub(crate) async fn find(connection: &Connection, id: EventId) -> Result<Option<RecordedEvent>> {
    connection
        .query(SELECT_EVENT)
        .bind(Uuid::from_bytes(id.to_bytes()))
        .use_write_connection()
        .select_one_as::<EventRow>()
        .await
        .map(into_event)
}

/// Returns the event of a row that a search found
fn into_event(row: Option<EventRow>) -> Option<RecordedEvent> {
    row.map(|row| row.into_position_and_event().1)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::find_in_transaction;
    use crate::append_in_transaction;
    use crate::testing::{TestDatabase, event};

    #[tokio::test]
    async fn find_in_transaction_with_uncommitted_event_returns_it() {
        let database = TestDatabase::new().await;
        let opened = event("account.opened", &[]);
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        append_in_transaction(&mut transaction, opened.clone())
            .await
            .expect("the append should succeed");

        let found = find_in_transaction(&mut transaction, opened.id())
            .await
            .expect("the search should succeed")
            .expect("the transaction should see the event");

        assert_eq!(found.into_event(), opened);
    }
}
