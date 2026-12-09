//! The translation of the errors of the database into the errors of the log
//!
//! Each error of the log has the variant `StoreUnavailable` for a fault that
//! can go away without a change to the application. It has the variant
//! `StoreFailed` for each other fault. The functions of this module choose
//! the variant, and they keep the error of Laravel as the source.

use evan::{
    AcknowledgeEventsError, AppendEventError, FindEventError, ReadEventError, SelectEventsError,
};
use laravel::Error;
use laravel::db::DatabaseError;

/// The SQLSTATE codes of a server that cannot serve the connection now
///
/// The class `08` is a fault of the connection. The codes `57P01` to `57P03`
/// tell that the server shuts down or starts.
const UNAVAILABLE_CODES: [&str; 4] = ["08", "57P01", "57P02", "57P03"];

/// Returns `true` if the error tells that the database cannot be reached now
pub(crate) fn is_unavailable(error: &Error) -> bool {
    let Some(error) = error.downcast_ref::<DatabaseError>() else {
        return false;
    };
    if error.is_lost_connection() {
        return true;
    }

    match error {
        DatabaseError::Database(server) => server.code.as_deref().is_some_and(|code| {
            UNAVAILABLE_CODES
                .iter()
                .any(|prefix| code.starts_with(prefix))
        }),
        DatabaseError::Io(_)
        | DatabaseError::Tls(_)
        | DatabaseError::PoolTimedOut
        | DatabaseError::PoolClosed => true,
        DatabaseError::Encode(_)
        | DatabaseError::ColumnDecode { .. }
        | DatabaseError::ColumnNotFound(_)
        | DatabaseError::Protocol(_) => false,
        _ => false,
    }
}

/// Returns the error of an acknowledgement for an error of the database
pub(crate) fn acknowledge_error(error: Error) -> AcknowledgeEventsError {
    if is_unavailable(&error) {
        return AcknowledgeEventsError::StoreUnavailable {
            source: error.into(),
        };
    }

    AcknowledgeEventsError::StoreFailed {
        source: error.into(),
    }
}

/// Returns the error of an append for an error of the database
pub(crate) fn append_error(error: Error) -> AppendEventError {
    if is_unavailable(&error) {
        return AppendEventError::StoreUnavailable {
            source: error.into(),
        };
    }

    AppendEventError::StoreFailed {
        source: error.into(),
    }
}

/// Returns the error of a search by id for an error of the database
pub(crate) fn find_error(error: Error) -> FindEventError {
    if is_unavailable(&error) {
        return FindEventError::StoreUnavailable {
            source: error.into(),
        };
    }

    FindEventError::StoreFailed {
        source: error.into(),
    }
}

/// Returns the error of a read for an error of the database
pub(crate) fn read_error(error: Error) -> ReadEventError {
    if is_unavailable(&error) {
        return ReadEventError::StoreUnavailable {
            source: error.into(),
        };
    }

    ReadEventError::StoreFailed {
        source: error.into(),
    }
}

/// Returns the error of a selection for an error of the database
pub(crate) fn select_error(error: Error) -> SelectEventsError {
    if is_unavailable(&error) {
        return SelectEventsError::StoreUnavailable {
            source: error.into(),
        };
    }

    SelectEventsError::StoreFailed {
        source: error.into(),
    }
}
