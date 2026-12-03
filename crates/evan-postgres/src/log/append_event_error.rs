//! The error of an append to the log

use std::error::Error;

use crate::store_fault::StoreFault;

/// An error that [`Log::append`] returns when it cannot record an event
///
/// Each variant keeps the error of the database driver as its `source`. Thus
/// a reporter that shows the chain of sources shows the details of the
/// database.
///
/// After most errors, the log did not record the event. One case is
/// different: if the connection fails while the database commits, the event
/// can be recorded or not. Then a later subscription shows if the log
/// contains the event.
///
/// [`Log::append`]: super::Log::append
///
/// # Examples
///
/// ```
/// use evan_postgres::AppendEventError;
///
/// fn advice(error: &AppendEventError) -> &'static str {
///     match error {
///         AppendEventError::StoreUnavailable { .. } => "check the connection to the database",
///         AppendEventError::SchemaMissing { .. } => "call `migrate` when the application starts",
///         AppendEventError::StatementRejected { .. } | AppendEventError::StoreFailed { .. } => {
///             "read the source of the error"
///         }
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum AppendEventError {
    /// The database cannot be reached, or the pool has no open connection
    #[error("failed to reach the database")]
    StoreUnavailable {
        /// The error of the database driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The table of events does not exist
    ///
    /// The application did not call [`migrate`] for this database.
    ///
    /// [`migrate`]: crate::migrate()
    #[error("failed to find the table of the event log")]
    SchemaMissing {
        /// The error of the database driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database refused a statement of the append and returned an error
    #[error("failed to append the event, because the database rejected a statement")]
    StatementRejected {
        /// The error of the database driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database driver reported a different fault
    #[error("failed to append the event")]
    StoreFailed {
        /// The error of the database driver
        source: Box<dyn Error + Send + Sync>,
    },
}

impl AppendEventError {
    /// Returns the variant that agrees with the class of a fault
    pub(super) fn from_fault(fault: StoreFault) -> Self {
        match fault {
            StoreFault::Unavailable { source } => Self::StoreUnavailable { source },
            StoreFault::SchemaMissing { source } => Self::SchemaMissing { source },
            StoreFault::Rejected { source } => Self::StatementRejected { source },
            StoreFault::DriverFailed { source } => Self::StoreFailed { source },
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::error::Error;
    use std::io;

    use super::AppendEventError;

    fn cause() -> Box<dyn Error + Send + Sync> {
        Box::new(io::Error::other("connection refused"))
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<AppendEventError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<AppendEventError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<AppendEventError>();
    }

    #[test]
    fn source_returns_the_cause() {
        let error = AppendEventError::StoreUnavailable { source: cause() };

        let source = error.source().map(ToString::to_string);

        assert_eq!(source, Some("connection refused".to_owned()));
    }

    #[test]
    fn to_string_with_schema_missing_states_the_missing_table() {
        let error = AppendEventError::SchemaMissing { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to find the table of the event log");
    }

    #[test]
    fn to_string_with_statement_rejected_states_the_rejection() {
        let error = AppendEventError::StatementRejected { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to append the event, because the database rejected a statement"
        );
    }

    #[test]
    fn to_string_with_store_failed_states_the_failed_append() {
        let error = AppendEventError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to append the event");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unreachable_database() {
        let error = AppendEventError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to reach the database");
    }
}
