//! The error of a transactional subscription that cannot advance

use std::error::Error;

use crate::database;

/// An error that [`TransactionalSubscription::advance`] returns when it
/// cannot move a subscription to its next event
///
/// An error never moves the place forward. If PostgreSQL rejected a
/// statement in a transaction, it rejects each later statement of that
/// transaction. Roll the transaction back before you use the connection
/// again. The rollback returns the place to its value before the
/// transaction, so it also undoes each earlier advance of that transaction.
///
/// The source of each variant is the error of `sqlx`, a `sqlx::Error`. If
/// PostgreSQL rejected a statement, this error has the SQLSTATE code of the
/// server.
///
/// [`TransactionalSubscription::advance`]: crate::TransactionalSubscription::advance
///
/// # Examples
///
/// ```
/// use evan_postgres::AdvanceSubscriptionError;
///
/// fn advice(error: &AdvanceSubscriptionError) -> &'static str {
///     match error {
///         AdvanceSubscriptionError::StoreUnavailable { .. } => "try again later",
///         AdvanceSubscriptionError::StoreFailed { .. } => "read the source of the error",
///     }
/// }
/// ```
///
/// This function reads the SQLSTATE code of an error, if PostgreSQL gave
/// one:
///
/// ```
/// use evan_postgres::AdvanceSubscriptionError;
///
/// fn sqlstate(error: &AdvanceSubscriptionError) -> Option<String> {
///     let (AdvanceSubscriptionError::StoreUnavailable { source }
///     | AdvanceSubscriptionError::StoreFailed { source }) = error;
///     let database_error = source.downcast_ref::<sqlx::Error>()?.as_database_error()?;
///
///     Some(database_error.code()?.into_owned())
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum AdvanceSubscriptionError {
    /// The database cannot be reached now
    ///
    /// A later call can succeed without a change to the application.
    #[error("failed to advance the subscription, because the store is unavailable")]
    StoreUnavailable {
        /// The error of `sqlx`
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database driver reported a different fault
    ///
    /// If PostgreSQL rejected a statement, the source contains the diagnostic
    /// of the server, with its SQLSTATE code. PostgreSQL rejects the first
    /// statement of the function if the connection has no open transaction.
    #[error("failed to advance the subscription")]
    StoreFailed {
        /// The error of `sqlx`
        source: Box<dyn Error + Send + Sync>,
    },
}

impl AdvanceSubscriptionError {
    /// Returns the variant that agrees with an error of the driver
    ///
    /// The variant keeps the error of the driver as its source.
    pub(super) fn from_driver(error: sqlx::Error) -> Self {
        if database::is_unavailable(&error) {
            return Self::StoreUnavailable {
                source: Box::new(error),
            };
        }

        Self::StoreFailed {
            source: Box::new(error),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::error::Error;
    use std::io;

    use super::AdvanceSubscriptionError;

    fn cause() -> Box<dyn Error + Send + Sync> {
        Box::new(io::Error::other("connection refused"))
    }

    fn variant(error: &AdvanceSubscriptionError) -> &'static str {
        match error {
            AdvanceSubscriptionError::StoreUnavailable { .. } => "store unavailable",
            AdvanceSubscriptionError::StoreFailed { .. } => "store failed",
        }
    }

    #[test]
    fn from_driver_with_closed_pool_returns_store_unavailable() {
        let error = sqlx::Error::PoolClosed;

        let error = AdvanceSubscriptionError::from_driver(error);

        assert_eq!(variant(&error), "store unavailable");
    }

    #[test]
    fn from_driver_with_protocol_error_returns_store_failed() {
        let error = sqlx::Error::Protocol("unexpected message".to_owned());

        let error = AdvanceSubscriptionError::from_driver(error);

        assert_eq!(variant(&error), "store failed");
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<AdvanceSubscriptionError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<AdvanceSubscriptionError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<AdvanceSubscriptionError>();
    }

    #[test]
    fn source_returns_the_cause() {
        let error = AdvanceSubscriptionError::StoreUnavailable { source: cause() };

        let source = error.source().map(ToString::to_string);

        assert_eq!(source, Some("connection refused".to_owned()));
    }

    #[test]
    fn to_string_with_store_failed_states_the_failed_step() {
        let error = AdvanceSubscriptionError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to advance the subscription");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unavailable_store() {
        let error = AdvanceSubscriptionError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to advance the subscription, because the store is unavailable"
        );
    }
}
