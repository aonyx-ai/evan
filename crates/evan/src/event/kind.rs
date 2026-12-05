//! The kind of an event

typed_fields::name! {
    /// The kind of an event, as a name that the application chooses
    ///
    /// A reader uses the kind to decide how to decode the payload of an event.
    /// Evan accepts any text as a kind and keeps no list of kinds. So a reader
    /// can still carry an event whose kind it does not know. Each recorded
    /// event keeps its kind, so the name must not change when the application
    /// renames a Rust type or a variant.
    ///
    /// A store can refuse a text that it cannot keep. The append of the
    /// event then returns an error. For example, a store in PostgreSQL does
    /// not accept the NUL character, and the store in memory does. Thus do
    /// not use this character in a kind.
    ///
    /// A store can also refuse a long text, because it keeps an index of the
    /// kinds. Thus use a short identifier as a kind, and put longer data
    /// in the payload. The stores of Evan accept a kind of 2,000 bytes or
    /// less.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Kind;
    ///
    /// let kind = Kind::new("account.opened");
    ///
    /// assert_eq!(kind.get(), "account.opened");
    /// ```
    Kind
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Kind;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Kind>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Kind>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Kind>();
    }
}
