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
    /// Give each reader of the log a name of its own, such as the name of a
    /// projection. Use each name in only one process at a time.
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
