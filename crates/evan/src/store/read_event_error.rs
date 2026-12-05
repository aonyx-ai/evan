//! The error of a read from the log

use std::error::Error;

/// An error that [`Subscription::next`] returns when its store cannot read
/// the next event
///
/// The [`Reader`] of the subscription creates the error, and the subscription
/// returns it without a change. Each variant keeps the error of the store as
/// its `source`. Thus a reporter that shows the chain of sources shows the
/// details of the store.
///
/// After an error, the subscription stays at the same place in the log. Thus
/// a later call to [`next`] tries to read the same event again, and the
/// subscription does not skip an event.
///
/// A fault can stay, such as a record that the store cannot decode. Each
/// later call then returns the same error, and the subscription cannot move
/// past that record. Thus read the source of the error before you try again.
///
/// [`Reader`]: super::Reader
/// [`Subscription::next`]: crate::Subscription::next
/// [`next`]: crate::Subscription::next
///
/// # Examples
///
/// ```
/// use evan::ReadEventError;
///
/// fn advice(error: &ReadEventError) -> &'static str {
///     match error {
///         ReadEventError::StoreUnavailable { .. } => "try again later",
///         ReadEventError::StoreFailed { .. } => "read the source of the error",
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum ReadEventError {
    /// The store cannot be reached now
    ///
    /// A later call can succeed without a change to the application.
    #[error("failed to read the next event, because the store is unavailable")]
    StoreUnavailable {
        /// The error of the store
        source: Box<dyn Error + Send + Sync>,
    },

    /// The store reported a different fault
    ///
    /// This includes a record that the store cannot decode into an event.
    #[error("failed to read the next event")]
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
    fn to_string_with_store_failed_states_the_failed_read() {
        let error = ReadEventError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to read the next event");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unavailable_store() {
        let error = ReadEventError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to read the next event, because the store is unavailable"
        );
    }
}
