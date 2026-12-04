//! The result of an append through a selection

/// The result of an append that a [`Selection`] guards
///
/// A guarded append can end in two ways without a fault of the store. Both
/// are a result that the application expects, so [`Selection::append`]
/// returns them as a value and not as an error.
///
/// The type is `must_use`. If the application ignores the value, it does not
/// know if the log contains its event.
///
/// [`Selection`]: crate::Selection
/// [`Selection::append`]: crate::Selection::append
///
/// # Examples
///
/// ```
/// use evan::AppendOutcome;
///
/// fn advice(outcome: AppendOutcome) -> &'static str {
///     match outcome {
///         AppendOutcome::Recorded => "continue",
///         AppendOutcome::SelectionOutdated => "select the events and decide again",
///     }
/// }
/// ```
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
#[must_use]
pub enum AppendOutcome {
    /// The log contains the event
    ///
    /// The log recorded the event in this call, or it already contained an
    /// event with the same id. The value does not tell which of the two
    /// occurred. Thus do not use it as the signal to do an effect outside the
    /// log one time only.
    Recorded,

    /// The log did not record the event, because the selection is outdated
    ///
    /// After the selection was read, the log recorded an event that the query
    /// of the selection selects. Thus the application decided without that
    /// event. Select the events again, and decide again.
    SelectionOutdated,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::AppendOutcome;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<AppendOutcome>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<AppendOutcome>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<AppendOutcome>();
    }
}
