//! The id of an event

mod parse_event_id_error;

use std::fmt;
use std::str::FromStr;

use uuid::Uuid;

pub use self::parse_event_id_error::ParseEventIdError;

/// The id of an event, which is different for each event
///
/// The id identifies one event in a log, in each process and after a restart.
/// Thus a person or a program can refer to an event, for example in a message
/// of a logger. A log records an event with a given id only one time.
///
/// The id is a UUID. A new [`Event`] gets a random id, so an application
/// usually does not create an id itself. The id does not tell the order of
/// the events.
///
/// The public API has no type of a UUID crate. The functions `to_bytes` and
/// `from_bytes` convert an id to 16 bytes and back, so an application can
/// store an id without a UUID crate. An id also converts to a text with
/// `to_string`, and back with `parse`.
///
/// `parse` accepts a UUID with or without hyphens, and with letters of each
/// case. Thus two different texts can give the same id. Compare two ids,
/// and not their texts.
///
/// [`Event`]: super::Event
///
/// # Examples
///
/// ```
/// use evan::EventId;
///
/// let id: EventId = "67e55044-10b1-426f-9247-bb680e5fe0c8".parse()?;
///
/// assert_eq!(id.to_string(), "67e55044-10b1-426f-9247-bb680e5fe0c8");
/// # Ok::<(), evan::ParseEventIdError>(())
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct EventId(Uuid);

impl EventId {
    /// Creates a random id
    ///
    /// The id is a UUID of version 4. Two calls return the same id only with
    /// a probability that an application can ignore.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::EventId;
    ///
    /// let first = EventId::random();
    /// let second = EventId::random();
    ///
    /// assert_ne!(first, second);
    /// ```
    #[must_use]
    pub fn random() -> Self {
        Self(Uuid::new_v4())
    }

    /// Creates an id from its 16 bytes
    ///
    /// A store uses this function when it reads an event. The function
    /// accepts each value, so it cannot fail.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::EventId;
    ///
    /// let id = EventId::from_bytes([0xab; 16]);
    ///
    /// assert_eq!(id.to_string(), "abababab-abab-abab-abab-abababababab");
    /// ```
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(Uuid::from_bytes(bytes))
    }

    /// Returns the 16 bytes of the id
    ///
    /// A store uses this function when it records an event.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::EventId;
    ///
    /// let id = EventId::from_bytes([0xab; 16]);
    ///
    /// assert_eq!(id.to_bytes(), [0xab; 16]);
    /// ```
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 16] {
        self.0.into_bytes()
    }
}

impl fmt::Display for EventId {
    /// Writes the id in the usual form of a UUID, with lowercase letters and
    /// hyphens
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

impl FromStr for EventId {
    type Err = ParseEventIdError;

    /// Converts a text in a form of a UUID to an id
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(text)
            .map(Self)
            .map_err(|error| ParseEventIdError::TextMalformed {
                source: Box::new(error),
            })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::EventId;

    #[test]
    fn from_bytes_keeps_the_bytes() {
        let bytes = [0x67; 16];

        let id = EventId::from_bytes(bytes);

        assert_eq!(id.to_bytes(), bytes);
    }

    #[test]
    fn from_str_with_other_text_returns_an_error() {
        let text = "not an id";

        let result = text.parse::<EventId>();

        assert!(result.is_err());
    }

    #[test]
    fn from_str_with_uuid_returns_the_id_of_that_text() {
        let text = "67e55044-10b1-426f-9247-bb680e5fe0c8";

        let id = text.parse::<EventId>().expect("the text should be an id");

        assert_eq!(id.to_string(), text);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<EventId>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<EventId>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<EventId>();
    }

    #[test]
    fn random_returns_a_different_id_for_each_call() {
        let first = EventId::random();

        let second = EventId::random();

        assert_ne!(first, second);
    }

    #[test]
    fn to_string_returns_the_form_of_a_uuid() {
        let id = EventId::from_bytes([0xab; 16]);

        let text = id.to_string();

        assert_eq!(text, "abababab-abab-abab-abab-abababababab");
    }
}
