//! The encoded metadata of an event

/// Data about an event itself, in the encoding that the application chose
///
/// The payload of an event holds the details of what occurred. The metadata
/// holds data that the application keeps for each event of each kind. Two
/// examples are the event that led to this event, and who asked for the
/// change. The application encodes the metadata, for example as JSON, and
/// decodes it again when it reads the event.
///
/// Evan keeps the bytes exactly as it receives them, and it does not read
/// them. It does not require valid UTF-8. The metadata has no effect on a
/// [`Query`], and none on the condition of an append.
///
/// An event always has metadata, and the metadata is empty by default. Thus
/// an application handles an event without metadata and an event with empty
/// metadata in the same way.
///
/// [`Query`]: crate::Query
///
/// # Examples
///
/// ```
/// use evan::Metadata;
///
/// let metadata = Metadata::new(br#"{"asked_by":"Ada"}"#);
///
/// assert_eq!(metadata.get(), br#"{"asked_by":"Ada"}"#);
/// ```
///
/// The default metadata is empty:
///
/// ```
/// use evan::Metadata;
///
/// let metadata = Metadata::default();
///
/// assert!(metadata.get().is_empty());
/// ```
#[derive(Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct Metadata(Vec<u8>);

impl Metadata {
    /// Creates metadata from encoded bytes
    ///
    /// The metadata takes a vector without a copy. It copies a slice or an
    /// array.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Metadata;
    ///
    /// let metadata = Metadata::new(vec![0xff, 0x00]);
    ///
    /// assert_eq!(metadata.get(), [0xff, 0x00]);
    /// ```
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    /// Returns the encoded bytes of the metadata
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Metadata;
    ///
    /// let metadata = Metadata::new(b"asked by Ada");
    ///
    /// assert_eq!(metadata.get(), b"asked by Ada");
    /// ```
    pub fn get(&self) -> &[u8] {
        &self.0
    }
}

impl<const N: usize> From<&[u8; N]> for Metadata {
    fn from(bytes: &[u8; N]) -> Self {
        Self::new(bytes)
    }
}

impl From<&[u8]> for Metadata {
    fn from(bytes: &[u8]) -> Self {
        Self::new(bytes)
    }
}

impl From<Vec<u8>> for Metadata {
    fn from(bytes: Vec<u8>) -> Self {
        Self::new(bytes)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Metadata;

    #[test]
    fn default_returns_empty_metadata() {
        let metadata = Metadata::default();

        let bytes = metadata.get();

        assert!(bytes.is_empty());
    }

    #[test]
    fn from_with_array_returns_the_same_bytes() {
        let metadata = Metadata::from(&[0xff, 0x00, 0x80]);

        let bytes = metadata.get();

        assert_eq!(bytes, [0xff, 0x00, 0x80]);
    }

    #[test]
    fn from_with_slice_returns_the_same_bytes() {
        let metadata = Metadata::from([0xff, 0x00, 0x80].as_slice());

        let bytes = metadata.get();

        assert_eq!(bytes, [0xff, 0x00, 0x80]);
    }

    #[test]
    fn from_with_vector_returns_the_same_bytes() {
        let metadata = Metadata::from(vec![0xff, 0x00, 0x80]);

        let bytes = metadata.get();

        assert_eq!(bytes, [0xff, 0x00, 0x80]);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Metadata>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Metadata>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Metadata>();
    }
}
