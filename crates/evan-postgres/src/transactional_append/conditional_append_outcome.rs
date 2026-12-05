//! The result of a conditional append in a transaction of the application

/// The result of [`append_in_transaction_unless_selected`]
///
/// A conditional append can end in two ways without a fault of the store.
/// Both are a result that the application expects, so the function returns
/// them as a value and not as an error.
///
/// The type is `must_use`. If the application ignores the value, it does not
/// know if the log refused the event.
///
/// [`append_in_transaction_unless_selected`]: crate::append_in_transaction_unless_selected
///
/// # Examples
///
/// ```
/// use evan_postgres::ConditionalAppendOutcome;
///
/// fn advice(outcome: ConditionalAppendOutcome) -> &'static str {
///     match outcome {
///         ConditionalAppendOutcome::Recorded => "commit the transaction",
///         ConditionalAppendOutcome::Refused => "tell the user that the name is taken",
///     }
/// }
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
#[must_use]
pub enum ConditionalAppendOutcome {
    /// The log holds the event, or holds it after the commit
    ///
    /// The function recorded the event in this call, or the log already
    /// contained an event with the same id. The value does not tell which of
    /// the two occurred. The log keeps an event of this call only if the
    /// transaction commits.
    Recorded,

    /// The function recorded nothing, because the log holds a selected event
    ///
    /// The log holds an event that the query of the call selects. This
    /// includes an event that the same transaction recorded before.
    Refused,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::ConditionalAppendOutcome;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<ConditionalAppendOutcome>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<ConditionalAppendOutcome>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<ConditionalAppendOutcome>();
    }
}
