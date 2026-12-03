//! The error of a read from the log

use std::error::Error;

use crate::store_fault::StoreFault;

/// An error that [`Subscription::next`] returns when it cannot read the next
/// event
///
/// Each variant keeps the error of the database driver as its `source`. Thus
/// a reporter that shows the chain of sources shows the details of the
/// database.
///
/// After an error, the subscription stays at the same place in the log. Thus
/// a later call to [`next`] tries to read the same event again, and the
/// subscription does not skip an event.
///
/// [`Subscription::next`]: super::Subscription::next
/// [`next`]: super::Subscription::next
///
/// # Examples
///
/// ```
/// use evan_postgres::{Log, ReadEventError};
///
/// # async fn example(log: Log) {
/// let mut subscription = log.subscribe();
///
/// match subscription.next().await {
///     Ok(Some(event)) => assert!(!event.kind().get().is_empty()),
///     Ok(None) => {}
///     Err(ReadEventError::SchemaMissing { .. }) => {}
///     Err(error) => panic!("{error}"),
/// }
/// # }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum ReadEventError {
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

    /// The database refused the statement of the read and returned an error
    #[error("failed to read the next event, because the database rejected a statement")]
    StatementRejected {
        /// The error of the database driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database driver reported a different fault
    ///
    /// This includes a row that the driver cannot decode into an event.
    #[error("failed to read the next event")]
    StoreFailed {
        /// The error of the database driver
        source: Box<dyn Error + Send + Sync>,
    },
}

impl ReadEventError {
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

    use super::ReadEventError;

    fn cause() -> Box<dyn Error + Send + Sync> {
        Box::new(io::Error::other("connection refused"))
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<ReadEventError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<ReadEventError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<ReadEventError>();
    }

    #[test]
    fn source_returns_the_cause() {
        let error = ReadEventError::StoreUnavailable { source: cause() };

        let source = error.source().map(ToString::to_string);

        assert_eq!(source, Some("connection refused".to_owned()));
    }

    #[test]
    fn to_string_with_schema_missing_states_the_missing_table() {
        let error = ReadEventError::SchemaMissing { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to find the table of the event log");
    }

    #[test]
    fn to_string_with_statement_rejected_states_the_rejection() {
        let error = ReadEventError::StatementRejected { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to read the next event, because the database rejected a statement"
        );
    }

    #[test]
    fn to_string_with_store_failed_states_the_failed_read() {
        let error = ReadEventError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to read the next event");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unreachable_database() {
        let error = ReadEventError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to reach the database");
    }
}
