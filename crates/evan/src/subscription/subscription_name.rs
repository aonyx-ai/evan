//! The name of a subscription

typed_fields::name! {
    /// The name of a subscription, which the application chooses
    ///
    /// A log keeps the place of a subscription under its name. A later
    /// subscription with the same name continues at this place. Thus the
    /// name must not change while the application wants to continue at the
    /// saved place. A subscription with a new name starts at the beginning
    /// of the log.
    ///
    /// Give each part of the application that reads the log a name of its
    /// own. An example is the name of the table that this part builds.
    ///
    /// Do not use two subscriptions of a log with the same name at the same
    /// time. Each one saves its own place under the name, so the last
    /// acknowledgment replaces the other.
    ///
    /// A store can refuse a name that it cannot keep. For example, a store
    /// in PostgreSQL does not accept the NUL character. A read with such a
    /// name returns an error.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::SubscriptionName;
    ///
    /// let name = SubscriptionName::new("accounts");
    ///
    /// assert_eq!(name.get(), "accounts");
    /// ```
    SubscriptionName
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::SubscriptionName;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<SubscriptionName>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<SubscriptionName>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<SubscriptionName>();
    }
}
