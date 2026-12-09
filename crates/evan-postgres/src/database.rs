//! The errors of the database, sorted into the errors of the log
//!
//! A caller of the log can tell only two conditions apart: the database
//! cannot be reached, or a different fault occurred. This module decides
//! between the two in one place. Each error of the log keeps the error of
//! `sqlx` as its source, so the caller still gets each detail.

use evan::{
    AcknowledgeEventsError, AppendEventError, FindEventError, ReadEventError, SelectEventsError,
};

/// The SQLSTATE codes, or their prefixes, that tell that the database stops
/// or refuses connections
///
/// The class `08` contains the connection exceptions. The codes `57P01` to
/// `57P03` tell that the server shuts down or cannot accept a connection now.
const UNAVAILABLE_CODES: [&str; 4] = ["08", "57P01", "57P02", "57P03"];

/// Returns `true` if an error of the driver tells that the database cannot
/// be reached
///
/// This includes a pool that is closed, and a pool that gives no connection
/// before its timeout.
pub(crate) fn is_unavailable(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::Io(_)
        | sqlx::Error::Tls(_)
        | sqlx::Error::PoolTimedOut
        | sqlx::Error::PoolClosed
        | sqlx::Error::WorkerCrashed => true,
        sqlx::Error::Database(database) => database.code().is_some_and(|code| {
            UNAVAILABLE_CODES
                .iter()
                .any(|prefix| code.starts_with(prefix))
        }),
        sqlx::Error::Configuration(_)
        | sqlx::Error::InvalidArgument(_)
        | sqlx::Error::Protocol(_)
        | sqlx::Error::RowNotFound
        | sqlx::Error::TypeNotFound { .. }
        | sqlx::Error::ColumnIndexOutOfBounds { .. }
        | sqlx::Error::ColumnNotFound(_)
        | sqlx::Error::ColumnDecode { .. }
        | sqlx::Error::Encode(_)
        | sqlx::Error::Decode(_)
        | sqlx::Error::AnyDriverError(_)
        | sqlx::Error::InvalidSavePointStatement
        | sqlx::Error::BeginFailed => false,
        _ => false,
    }
}

/// Returns the error of an acknowledgment that has an error of the driver as
/// its source
pub(crate) fn acknowledge_error(error: sqlx::Error) -> AcknowledgeEventsError {
    if is_unavailable(&error) {
        return AcknowledgeEventsError::StoreUnavailable {
            source: Box::new(error),
        };
    }

    AcknowledgeEventsError::StoreFailed {
        source: Box::new(error),
    }
}

/// Returns the error of an append that has an error of the driver as its
/// source
pub(crate) fn append_error(error: sqlx::Error) -> AppendEventError {
    if is_unavailable(&error) {
        return AppendEventError::StoreUnavailable {
            source: Box::new(error),
        };
    }

    AppendEventError::StoreFailed {
        source: Box::new(error),
    }
}

/// Returns the error of a search for an event that has an error of the
/// driver as its source
pub(crate) fn find_error(error: sqlx::Error) -> FindEventError {
    if is_unavailable(&error) {
        return FindEventError::StoreUnavailable {
            source: Box::new(error),
        };
    }

    FindEventError::StoreFailed {
        source: Box::new(error),
    }
}

/// Returns the error of a read that has an error of the driver as its source
pub(crate) fn read_error(error: sqlx::Error) -> ReadEventError {
    if is_unavailable(&error) {
        return ReadEventError::StoreUnavailable {
            source: Box::new(error),
        };
    }

    ReadEventError::StoreFailed {
        source: Box::new(error),
    }
}

/// Returns the error of a selection that has an error of the driver as its
/// source
pub(crate) fn select_error(error: sqlx::Error) -> SelectEventsError {
    if is_unavailable(&error) {
        return SelectEventsError::StoreUnavailable {
            source: Box::new(error),
        };
    }

    SelectEventsError::StoreFailed {
        source: Box::new(error),
    }
}

/// Returns the time of the clock of the database
///
/// A test compares the time of an event with this clock, and not with the
/// clock of the test. The database can run on a different machine, with a
/// different clock. The function takes a pool, or the connection of an open
/// transaction. The clock of a database is after 1970, so the function takes
/// the number of the database as a time after the Unix epoch.
///
/// # Errors
///
/// Returns the error of the driver if the statement fails.
#[cfg(test)]
pub(crate) async fn clock(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<std::time::SystemTime, sqlx::Error> {
    let microseconds: i64 =
        sqlx::query_scalar("SELECT (EXTRACT(EPOCH FROM clock_timestamp()) * 1000000)::BIGINT")
            .fetch_one(executor)
            .await?;
    let since_epoch = std::time::Duration::from_micros(microseconds.unsigned_abs());

    Ok(std::time::SystemTime::UNIX_EPOCH + since_epoch)
}

/// Gives each event without a time of recording the time of the clock of the
/// database
///
/// A test uses the function as an application that gives its old events a
/// time before it requires a time in each row.
///
/// # Errors
///
/// Returns the error of the driver if the statement fails.
#[cfg(test)]
pub(crate) async fn give_each_event_a_time(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE evan_events SET recorded_at = clock_timestamp() WHERE recorded_at IS NULL")
        .execute(executor)
        .await?;

    Ok(())
}

/// Records an event with the statement of Evan 0.3.0
///
/// The statement gives the columns of that version only. So it gives no
/// time of recording and no metadata, and the database sets both from the
/// defaults of the columns. A test uses the function as an application of
/// 0.3.0 that still appends while a newer version changes the tables.
///
/// # Errors
///
/// Returns the error of the driver if the statement fails.
#[cfg(test)]
pub(crate) async fn insert_of_0_3_0(
    executor: impl sqlx::PgExecutor<'_>,
    event: &evan::Event,
) -> Result<(), sqlx::Error> {
    let tags: Vec<&str> = event.tags().iter().map(evan::Tag::get).collect();

    sqlx::query(
        "INSERT INTO evan_events (id, kind, tags, payload) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(sqlx::types::Uuid::from_bytes(event.id().to_bytes()))
    .bind(event.kind().get())
    .bind(tags)
    .bind(event.payload().get())
    .execute(executor)
    .await?;

    Ok(())
}

/// Records an event with an empty time of recording
///
/// # Errors
///
/// Returns the error of the driver if the statement fails. A table that
/// requires a time in each row rejects the statement.
#[cfg(test)]
pub(crate) async fn insert_without_a_time(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO evan_events (id, kind, tags, payload, recorded_at) \
         VALUES (gen_random_uuid(), 'account.opened', '{}', '', NULL)",
    )
    .execute(executor)
    .await?;

    Ok(())
}

/// Returns each row of the table of events as one line of text, in the order
/// of the log
///
/// The text holds each column of the row. So a test can compare the rows
/// before and after a change of the table.
///
/// # Errors
///
/// Returns the error of the driver if the statement fails.
#[cfg(test)]
pub(crate) async fn rows_of_events(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT row_to_json(event)::TEXT FROM evan_events AS event ORDER BY position",
    )
    .fetch_all(executor)
    .await
}

/// Returns the SQLSTATE code of the source of an error, for the assertions of
/// tests
#[cfg(test)]
pub(crate) fn sqlstate(source: &(dyn std::error::Error + 'static)) -> Option<String> {
    source
        .downcast_ref::<sqlx::Error>()?
        .as_database_error()?
        .code()
        .map(std::borrow::Cow::into_owned)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::io;

    use super::is_unavailable;

    #[test]
    fn is_unavailable_with_closed_pool_returns_true() {
        let error = sqlx::Error::PoolClosed;

        let unavailable = is_unavailable(&error);

        assert!(unavailable);
    }

    #[test]
    fn is_unavailable_with_connection_refused_returns_true() {
        let error = sqlx::Error::Io(io::ErrorKind::ConnectionRefused.into());

        let unavailable = is_unavailable(&error);

        assert!(unavailable);
    }

    #[test]
    fn is_unavailable_with_pool_timeout_returns_true() {
        let error = sqlx::Error::PoolTimedOut;

        let unavailable = is_unavailable(&error);

        assert!(unavailable);
    }

    #[test]
    fn is_unavailable_with_protocol_error_returns_false() {
        let error = sqlx::Error::Protocol("unexpected message".to_owned());

        let unavailable = is_unavailable(&error);

        assert!(!unavailable);
    }
}
