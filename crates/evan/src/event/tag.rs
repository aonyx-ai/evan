//! A tag of an event

typed_fields::name! {
    /// A tag of an event, as a text that the application chooses
    ///
    /// A tag tells what an event is about, such as one account or one user.
    /// An event can have several tags, because it can be about several
    /// things. An application selects the events of one thing by a tag, with
    /// a [`Query`]. It does not need to decode a payload for that.
    ///
    /// Evan accepts any text as a tag and keeps no list of tags. It compares
    /// two tags as full texts and does not interpret a part of them. An
    /// application usually joins the type of a thing and its id, such as
    /// `account:123`.
    ///
    /// A store can refuse a text that it cannot keep. The append of the
    /// event then returns an error. For example, a store in PostgreSQL does
    /// not accept the NUL character, and the store in memory does. Thus do
    /// not use this character in a tag.
    ///
    /// A store can also refuse a long text, because it keeps an index of the
    /// tags. Thus use a short identifier as a tag, and put longer data
    /// in the payload. The stores of Evan accept a tag of 2,000 bytes or
    /// less.
    ///
    /// [`Query`]: crate::Query
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Tag;
    ///
    /// let tag = Tag::new("account:123");
    ///
    /// assert_eq!(tag.get(), "account:123");
    /// ```
    Tag
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Tag;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Tag>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Tag>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Tag>();
    }
}
