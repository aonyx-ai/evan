//! The encoded payload of an event

/// The details of an event, in the encoding that the application chose
///
/// The application encodes the details of an event, for example as JSON, and
/// decodes them again when it reads the event. Evan keeps the bytes exactly as
/// it receives them. It does not require valid UTF-8, and it does not check the
/// bytes against the kind of the event.
///
/// # Examples
///
/// ```
/// use evan::Payload;
///
/// let payload = Payload::new(br#"{"owner":"Ada"}"#);
///
/// assert_eq!(payload.get(), br#"{"owner":"Ada"}"#);
/// ```
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct Payload(Vec<u8>);

impl Payload {
    /// Creates a payload from encoded bytes
    ///
    /// The payload takes a vector without a copy. It copies a slice or an
    /// array.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Payload;
    ///
    /// let payload = Payload::new(vec![0xff, 0x00]);
    ///
    /// assert_eq!(payload.get(), [0xff, 0x00]);
    /// ```
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    /// Returns the encoded bytes of the payload
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Payload;
    ///
    /// let payload = Payload::new(b"opened");
    ///
    /// assert_eq!(payload.get(), b"opened");
    /// ```
    pub fn get(&self) -> &[u8] {
        &self.0
    }
}

impl<const N: usize> From<&[u8; N]> for Payload {
    fn from(bytes: &[u8; N]) -> Self {
        Self::new(bytes)
    }
}

impl From<&[u8]> for Payload {
    fn from(bytes: &[u8]) -> Self {
        Self::new(bytes)
    }
}

impl From<Vec<u8>> for Payload {
    fn from(bytes: Vec<u8>) -> Self {
        Self::new(bytes)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Payload;

    #[test]
    fn from_with_array_returns_the_same_bytes() {
        let payload = Payload::from(&[0xff, 0x00, 0x80]);

        let bytes = payload.get();

        assert_eq!(bytes, [0xff, 0x00, 0x80]);
    }

    #[test]
    fn from_with_slice_returns_the_same_bytes() {
        let payload = Payload::from([0xff, 0x00, 0x80].as_slice());

        let bytes = payload.get();

        assert_eq!(bytes, [0xff, 0x00, 0x80]);
    }

    #[test]
    fn from_with_vector_returns_the_same_bytes() {
        let payload = Payload::from(vec![0xff, 0x00, 0x80]);

        let bytes = payload.get();

        assert_eq!(bytes, [0xff, 0x00, 0x80]);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Payload>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Payload>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Payload>();
    }
}
