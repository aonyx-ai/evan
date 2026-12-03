//! A reader that pulls the events of a log

use crate::{Event, ReadEventError, Reader};

/// A reader that returns the events of a [`Log`] in the order of recording
///
/// [`Log::subscribe`] creates a subscription at the beginning of the log.
/// Each call to [`next`] returns the next event, until the subscription has
/// returned all events of the log. The subscription keeps its place in the log
/// privately, and it returns each event one time. Each subscription has its
/// own place, so two subscriptions do not change each other.
///
/// The place is only in the memory of the process. When the subscription is
/// dropped, the place is lost, and a new subscription starts at the beginning
/// of the log again.
///
/// A subscription sees each event that any handle of the log appends, also
/// after the subscription was created.
///
/// [`Log`]: crate::Log
/// [`Log::subscribe`]: crate::Log::subscribe
/// [`next`]: Subscription::next
///
/// # Examples
///
/// ```
/// use evan::memory::Store;
/// use evan::{Event, Log};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let log = Log::new(Store::new());
/// log.append(Event::builder().kind("account.opened").payload(b"{}").build())
///     .await?;
/// log.append(Event::builder().kind("account.closed").payload(b"{}").build())
///     .await?;
///
/// let mut subscription = log.subscribe();
/// let mut kinds = Vec::new();
/// while let Some(event) = subscription.next().await? {
///     kinds.push(event.kind().get().to_owned());
/// }
///
/// assert_eq!(kinds, ["account.opened", "account.closed"]);
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Subscription {
    /// The reader of the store, which holds the place of the subscription
    reader: Box<dyn Reader>,
}

impl Subscription {
    /// Creates a subscription that reads through a reader of a store
    pub(crate) fn new(reader: Box<dyn Reader>) -> Self {
        Self { reader }
    }

    /// Returns the next event of the log, or `None` when no event is left
    ///
    /// `None` does not mean that the subscription is finished. It means that
    /// the subscription has returned every event that the log holds now. If
    /// the log records more events after that, a later call returns them.
    /// This is different from [`Iterator::next`], where `None` usually means
    /// the end.
    ///
    /// The function does not wait for new events. If no event is left, it
    /// returns `None`. To read events that come later, call the function
    /// again later.
    ///
    /// # Errors
    ///
    /// Returns a [`ReadEventError`] if the store cannot read the next event.
    /// The subscription then keeps its place, so the next call tries to read
    /// the same event again.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::memory::Store;
    /// use evan::{Event, Log};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let log = Log::new(Store::new());
    /// let mut subscription = log.subscribe();
    ///
    /// assert_eq!(subscription.next().await?, None);
    ///
    /// let event = Event::builder().kind("account.opened").payload(b"{}").build();
    /// log.append(event.clone()).await?;
    ///
    /// assert_eq!(subscription.next().await?, Some(event));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn next(&mut self) -> Result<Option<Event>, ReadEventError> {
        self.reader.next().await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Subscription;
    use crate::executor::block_on;
    use crate::memory::Store;
    use crate::store::offline::Offline;
    use crate::{Event, Log, ReadEventError};

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn variant(error: &ReadEventError) -> &'static str {
        match error {
            ReadEventError::StoreUnavailable { .. } => "store unavailable",
            ReadEventError::StoreFailed { .. } => "store failed",
        }
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Subscription>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Subscription>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Subscription>();
    }

    #[test]
    fn next_returns_the_event_of_the_store() {
        let log = Log::new(Store::new());
        block_on(log.append(event("account.opened"))).expect("append should succeed");
        let mut subscription = log.subscribe();

        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(next, Some(event("account.opened")));
    }

    #[test]
    fn next_with_unavailable_store_returns_the_error_of_the_store() {
        let mut subscription = Log::new(Offline).subscribe();

        let error = block_on(subscription.next()).expect_err("next should fail");

        assert_eq!(variant(&error), "store unavailable");
    }
}
