//! The error of the conversion of a text to the id of an event

use std::error::Error;

/// An error that the conversion of a text to an [`EventId`] returns when the
/// text is not an id
///
/// [`EventId`]: super::EventId
///
/// # Examples
///
/// ```
/// use evan::{EventId, ParseEventIdError};
///
/// let result: Result<EventId, ParseEventIdError> = "not an id".parse();
///
/// assert!(result.is_err());
/// ```
#[derive(Debug, thiserror::Error)]
pub enum ParseEventIdError {
    /// The text does not have the form of a UUID
    #[error("failed to read the text as the id of an event")]
    TextMalformed {
        /// The error of the parser, which tells what is wrong with the text
        source: Box<dyn Error + Send + Sync>,
    },
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::error::Error;
    use std::io;

    use super::ParseEventIdError;

    fn cause() -> Box<dyn Error + Send + Sync> {
        Box::new(io::Error::other("invalid character"))
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<ParseEventIdError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<ParseEventIdError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<ParseEventIdError>();
    }

    #[test]
    fn source_returns_the_cause() {
        let error = ParseEventIdError::TextMalformed { source: cause() };

        let source = error.source().map(ToString::to_string);

        assert_eq!(source, Some("invalid character".to_owned()));
    }

    #[test]
    fn to_string_with_text_malformed_states_the_failed_conversion() {
        let error = ParseEventIdError::TextMalformed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to read the text as the id of an event");
    }
}
