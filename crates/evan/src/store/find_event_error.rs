//! The error of a search for one event of the log

use std::error::Error;

/// An error that [`Log::find`] returns when its store cannot look for the
/// event with an id
///
/// The [`Store`] of the log creates the error, and the log returns it without
/// a change. Each variant keeps the error of the store as its `source`. Thus
/// a reporter that shows the chain of sources shows the details of the store.
///
/// An error does not tell if the log holds the event. A log that holds no
/// event with the id returns `Ok(None)`, and not an error. A search changes
/// nothing in the log. Thus the application can search again after an error.
///
/// [`Log::find`]: crate::Log::find
/// [`Store`]: super::Store
///
/// # Examples
///
/// ```
/// use evan::FindEventError;
///
/// fn advice(error: &FindEventError) -> &'static str {
///     match error {
///         FindEventError::StoreUnavailable { .. } => "try again later",
///         FindEventError::StoreFailed { .. } => "read the source of the error",
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum FindEventError {
    /// The store cannot be reached now
    ///
    /// A later call can succeed without a change to the application.
    #[error("failed to find the event, because the store is unavailable")]
    StoreUnavailable {
        /// The error of the store
        source: Box<dyn Error + Send + Sync>,
    },

    /// The store reported a different fault
    ///
    /// This includes a record that the store cannot decode into an event.
    #[error("failed to find the event")]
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

    use super::FindEventError;

    fn cause() -> Box<dyn Error + Send + Sync> {
        Box::new(io::Error::other("connection refused"))
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<FindEventError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<FindEventError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<FindEventError>();
    }

    #[test]
    fn source_returns_the_cause() {
        let error = FindEventError::StoreUnavailable { source: cause() };

        let source = error.source().map(ToString::to_string);

        assert_eq!(source, Some("connection refused".to_owned()));
    }

    #[test]
    fn to_string_with_store_failed_states_the_failed_search() {
        let error = FindEventError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to find the event");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unavailable_store() {
        let error = FindEventError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to find the event, because the store is unavailable"
        );
    }
}
