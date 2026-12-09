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
/// The source of each variant is the error of Laravel.
///
/// [`TransactionalSubscription::advance`]: crate::TransactionalSubscription::advance
///
/// # Examples
///
/// ```
/// use evan_laravel::AdvanceSubscriptionError;
///
/// fn advice(error: &AdvanceSubscriptionError) -> &'static str {
///     match error {
///         AdvanceSubscriptionError::StoreUnavailable { .. } => "try again later",
///         AdvanceSubscriptionError::StoreFailed { .. } => "read the source of the error",
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum AdvanceSubscriptionError {
    /// The database cannot be reached now
    ///
    /// A later call can succeed without a change to the application.
    #[error("failed to advance the subscription, because the store is unavailable")]
    StoreUnavailable {
        /// The error of Laravel
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database reported a different fault
    ///
    /// If PostgreSQL rejected a statement, the source contains the
    /// diagnostic of the server, with its SQLSTATE code.
    #[error("failed to advance the subscription")]
    StoreFailed {
        /// The error of Laravel
        source: Box<dyn Error + Send + Sync>,
    },
}

impl AdvanceSubscriptionError {
    /// Returns the variant that agrees with an error of the database
    ///
    /// The variant keeps the error of Laravel as its source.
    pub(super) fn from_driver(error: laravel::Error) -> Self {
        if database::is_unavailable(&error) {
            return Self::StoreUnavailable {
                source: error.into(),
            };
        }

        Self::StoreFailed {
            source: error.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::AdvanceSubscriptionError;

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
}
