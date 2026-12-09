//! The selection of events, and the append that a selection guards
//!
//! A selection remembers the last position of the log at its read. A guarded
//! append records its event only if the log holds no selected event after
//! that position. The check and the insert are one statement under the lock
//! of the log, so no other append can record a selected event between them.

use async_trait::async_trait;
use bon::Builder;
use evan::{AppendEventError, AppendOutcome, Event, Query, RecordedEvent, Selection, Tag};
use indoc::indoc;
use laravel::Result;
use laravel::db::{Connection, Transaction};
use uuid::Uuid;

use crate::condition;
use crate::database;
use crate::event_row::{EventRow, event_columns};
use crate::lock;
use crate::statement::Statement;
use crate::transactional_append::require_read_committed;

/// The position before the first event of the log
///
/// A guard at this position has read an empty log. Its append does not
/// look for the event at its position, because no such event exists.
pub(crate) const BEFORE_FIRST_EVENT: i64 = 0;

/// The statement that reads the last position of the log
const SELECT_LAST_POSITION: &str = indoc! {"
    SELECT COALESCE(MAX(position), 0)
    FROM evan_events
"};

/// The statement that tells if the log holds an event with an id
const SELECT_EVENT_EXISTS: &str = indoc! {"
    SELECT EXISTS (
        SELECT 1
        FROM evan_events
        WHERE id = $1
    )
"};

/// The guard of a selection that the store read outside a transaction
///
/// The guard begins a transaction of its own for each append.
#[derive(Debug, Builder)]
pub(crate) struct Guard {
    /// The connection of the store
    connection: Connection,

    /// The query of the selection
    query: Query,

    /// The last position of the log at the read of the selection
    position: i64,
}

impl Guard {
    /// Records an event unless the log holds a selected event after the
    /// position of the guard
    ///
    /// # Errors
    ///
    /// Returns the error of an append if a statement fails, or if the
    /// transaction has a different isolation level than `READ COMMITTED`.
    async fn record(&self, event: &Event) -> Result<AppendOutcome, AppendEventError> {
        let mut transaction = self
            .connection
            .begin()
            .await
            .map_err(database::append_error)?;
        require_read_committed(&mut transaction).await?;
        let outcome = record_unless_selected(&mut transaction, event, &self.query, self.position)
            .await
            .map_err(database::append_error)?;
        transaction.commit().await.map_err(database::append_error)?;

        Ok(outcome)
    }
}

#[async_trait]
impl evan::Guard for Guard {
    async fn append(&self, event: Event) -> Result<AppendOutcome, AppendEventError> {
        self.record(&event).await
    }
}

/// Reads the selected events on a connection, and returns a selection with
/// a guard
///
/// # Errors
///
/// Returns the error of the database if a statement fails.
pub(crate) async fn select(connection: &Connection, query: &Query) -> Result<Selection> {
    let last_position = connection
        .query(SELECT_LAST_POSITION)
        .use_write_connection()
        .scalar::<i64>()
        .await?;
    let rows = select_events(query)
        .on_connection(connection)
        .use_write_connection()
        .select_as::<EventRow>()
        .await?;
    let (events, position) = into_events(rows, last_position.unwrap_or(BEFORE_FIRST_EVENT));
    let guard = Guard::builder()
        .connection(connection.clone())
        .query(query.clone())
        .position(position)
        .build();

    Ok(Selection::builder().events(events).guard(guard).build())
}

/// Reads the selected events in a transaction, with the last position of
/// the log
///
/// # Errors
///
/// Returns the error of the database if a statement fails.
pub(crate) async fn read_selection(
    transaction: &mut Transaction<'_>,
    query: &Query,
) -> Result<(Vec<RecordedEvent>, i64)> {
    let last_position = transaction
        .query(SELECT_LAST_POSITION)
        .scalar::<i64>()
        .await?;
    let rows = select_events(query)
        .in_transaction(transaction)
        .select_as::<EventRow>()
        .await?;

    Ok(into_events(
        rows,
        last_position.unwrap_or(BEFORE_FIRST_EVENT),
    ))
}

/// Records an event unless the log holds a selected event after a position
///
/// The function takes the lock of the log first. If the log already holds
/// an event with the same id, it returns [`AppendOutcome::Recorded`], also
/// when the query selects that event.
///
/// # Errors
///
/// Returns the error of the database if a statement fails.
pub(crate) async fn record_unless_selected(
    transaction: &mut Transaction<'_>,
    event: &Event,
    query: &Query,
    position: i64,
) -> Result<AppendOutcome> {
    lock::acquire(transaction).await?;
    let inserted = insert_event_unless_selected(event, query, position)
        .in_transaction(transaction)
        .statement()
        .await?
        .rows_affected();
    if inserted > 0 {
        return Ok(AppendOutcome::Recorded);
    }

    let exists = transaction
        .query(SELECT_EVENT_EXISTS)
        .bind(Uuid::from_bytes(event.id().to_bytes()))
        .scalar::<bool>()
        .await?
        .unwrap_or(false);
    if exists {
        return Ok(AppendOutcome::Recorded);
    }

    Ok(AppendOutcome::SelectionOutdated)
}

/// Returns the events of the rows, and the higher of the last position and
/// the position of the last row
///
/// An append can commit between the two statements of a read. Thus a row
/// can have a higher position than the last position that the read found
/// first.
fn into_events(rows: Vec<EventRow>, last_position: i64) -> (Vec<RecordedEvent>, i64) {
    let mut position = last_position;
    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        let (selected_position, event) = row.into_position_and_event();
        position = position.max(selected_position);
        events.push(event);
    }

    (events, position)
}

/// Returns the statement that reads the selected events in their order
fn select_events(query: &Query) -> Statement {
    let mut statement = Statement::new(concat!(
        "SELECT ",
        event_columns!(),
        " FROM evan_events WHERE "
    ));
    condition::push_selected(&mut statement, query);
    statement.push(" ORDER BY position");

    statement
}

/// Returns the statement that inserts an event, unless the log holds a
/// selected event after a position
///
/// The statement also requires that the event at the position still exists,
/// unless the position is [`BEFORE_FIRST_EVENT`]. A log that lost events
/// after the read thus refuses the append.
fn insert_event_unless_selected(event: &Event, query: &Query, position: i64) -> Statement {
    let mut statement =
        Statement::new("INSERT INTO evan_events (id, kind, tags, payload, metadata) ");
    statement
        .push("SELECT ")
        .push_bind(Uuid::from_bytes(event.id().to_bytes()))
        .push(", ")
        .push_bind(event.kind().get().to_owned())
        .push(", ")
        .push_text_array(event.tags().iter().map(Tag::get))
        .push(", ")
        .push_bind(event.payload().get().to_vec())
        .push(", ")
        .push_bind(event.metadata().get().to_vec())
        .push(" WHERE NOT EXISTS (SELECT 1 FROM evan_events WHERE position > ")
        .push_bind(position)
        .push(" AND ");
    condition::push_selected(&mut statement, query);
    statement.push(")");
    if position != BEFORE_FIRST_EVENT {
        statement
            .push(" AND EXISTS (SELECT 1 FROM evan_events WHERE position = ")
            .push_bind(position)
            .push(")");
    }
    statement.push(" ON CONFLICT (id) DO NOTHING");

    statement
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Guard;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Guard>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Guard>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Guard>();
    }
}
