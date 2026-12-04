//! The error of an append to the log

use std::error::Error;

/// An error that an append returns when its store cannot record an event
///
/// [`Log::append`] and [`Selection::append`] return this error.
///
/// The [`Store`] of the log creates the error, and the log returns it without
/// a change. Each variant keeps the error of the store as its `source`. Thus
/// a reporter that shows the chain of sources shows the details of the store.
///
/// An error does not prove that the log did not record the event. For
/// example, a database can lose its connection after it committed the event.
/// To make sure that the log contains the event, keep a clone and append it
/// again. The log records an event with a given id only one time.
///
/// Append the event again in the same way as the first time. After an error
/// of [`Selection::append`], append it through the same selection.
/// [`Log::append`] makes no check, so it can record an event that the
/// selection refuses.
///
/// [`Log::append`]: crate::Log::append
/// [`Selection::append`]: crate::Selection::append
/// [`Store`]: super::Store
///
/// # Examples
///
/// ```
/// use evan::AppendEventError;
///
/// fn advice(error: &AppendEventError) -> &'static str {
///     match error {
///         AppendEventError::StoreUnavailable { .. } => "append the same event again",
///         AppendEventError::StoreFailed { .. } => "read the source of the error",
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum AppendEventError {
    /// The store cannot be reached now
    ///
    /// A later call can succeed without a change to the application.
    #[error("failed to append the event, because the store is unavailable")]
    StoreUnavailable {
        /// The error of the store
        source: Box<dyn Error + Send + Sync>,
    },

    /// The store reported a different fault
    #[error("failed to append the event")]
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
    fn to_string_with_store_failed_states_the_failed_append() {
        let error = AppendEventError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to append the event");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unavailable_store() {
        let error = AppendEventError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to append the event, because the store is unavailable"
        );
    }
}
