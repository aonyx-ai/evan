//! The error of a selection of events from the log

use std::error::Error;

/// An error that [`Log::select`] returns when its store cannot read the
/// events of a query
///
/// The [`Store`] of the log creates the error, and the log returns it without
/// a change. Each variant keeps the error of the store as its `source`. Thus
/// a reporter that shows the chain of sources shows the details of the store.
///
/// A selection changes nothing in the log. Thus the application can select
/// again after an error.
///
/// [`Log::select`]: crate::Log::select
/// [`Store`]: super::Store
///
/// # Examples
///
/// ```
/// use evan::SelectEventsError;
///
/// fn advice(error: &SelectEventsError) -> &'static str {
///     match error {
///         SelectEventsError::StoreUnavailable { .. } => "try again later",
///         SelectEventsError::StoreFailed { .. } => "read the source of the error",
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum SelectEventsError {
    /// The store cannot be reached now
    ///
    /// A later call can succeed without a change to the application.
    #[error("failed to select the events, because the store is unavailable")]
    StoreUnavailable {
        /// The error of the store
        source: Box<dyn Error + Send + Sync>,
    },

    /// The store reported a different fault
    ///
    /// This includes a record that the store cannot decode into an event.
    #[error("failed to select the events")]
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

    use super::SelectEventsError;

    fn cause() -> Box<dyn Error + Send + Sync> {
        Box::new(io::Error::other("connection refused"))
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<SelectEventsError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<SelectEventsError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<SelectEventsError>();
    }

    #[test]
    fn source_returns_the_cause() {
        let error = SelectEventsError::StoreUnavailable { source: cause() };

        let source = error.source().map(ToString::to_string);

        assert_eq!(source, Some("connection refused".to_owned()));
    }

    #[test]
    fn to_string_with_store_failed_states_the_failed_selection() {
        let error = SelectEventsError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to select the events");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unavailable_store() {
        let error = SelectEventsError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to select the events, because the store is unavailable"
        );
    }
}
