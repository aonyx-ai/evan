//! The error of an acknowledgment of events

use std::error::Error;

/// An error that [`Subscription::acknowledge`] returns when its store cannot
/// save the place of the subscription
///
/// The [`Reader`] of the subscription creates the error, and the subscription
/// returns it without a change. Each variant keeps the error of the store as
/// its `source`. Thus a reporter that shows the chain of sources shows the
/// details of the store.
///
/// After an error, the subscription stays at the same place in the log. A
/// later call to [`acknowledge`] tries to save this place again. If the place
/// is not saved, a later subscription with the same name returns the events
/// after the last saved place again.
///
/// [`Reader`]: super::Reader
/// [`Subscription::acknowledge`]: crate::Subscription::acknowledge
/// [`acknowledge`]: crate::Subscription::acknowledge
///
/// # Examples
///
/// ```
/// use evan::AcknowledgeEventsError;
///
/// fn advice(error: &AcknowledgeEventsError) -> &'static str {
///     match error {
///         AcknowledgeEventsError::StoreUnavailable { .. } => "try again later",
///         AcknowledgeEventsError::StoreFailed { .. } => "read the source of the error",
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum AcknowledgeEventsError {
    /// The store cannot be reached now
    ///
    /// A later call can succeed without a change to the application.
    #[error("failed to acknowledge the events, because the store is unavailable")]
    StoreUnavailable {
        /// The error of the store
        source: Box<dyn Error + Send + Sync>,
    },

    /// The store reported a different fault
    #[error("failed to acknowledge the events")]
    StoreFailed {
        /// The error of the store
        source: Box<dyn Error + Send + Sync>,
    },
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::error::Error;
    use std::io;

    use super::AcknowledgeEventsError;

    fn cause() -> Box<dyn Error + Send + Sync> {
        Box::new(io::Error::other("connection refused"))
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<AcknowledgeEventsError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<AcknowledgeEventsError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<AcknowledgeEventsError>();
    }

    #[test]
    fn source_returns_the_cause() {
        let error = AcknowledgeEventsError::StoreUnavailable { source: cause() };

        let source = error.source().map(ToString::to_string);

        assert_eq!(source, Some("connection refused".to_owned()));
    }

    #[test]
    fn to_string_with_store_failed_states_the_failed_acknowledgment() {
        let error = AcknowledgeEventsError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to acknowledge the events");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unavailable_store() {
        let error = AcknowledgeEventsError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to acknowledge the events, because the store is unavailable"
        );
    }
}
