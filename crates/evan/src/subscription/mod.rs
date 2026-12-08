//! A reader that pulls the events of a log

mod subscription_name;

pub use self::subscription_name::SubscriptionName;
use crate::{AcknowledgeEventsError, ReadEventError, Reader, RecordedEvent};

/// A reader that returns the events of a [`Log`] in the order of recording
///
/// [`Log::subscribe`] creates a subscription with a name. Each call to
/// [`next`] returns the next event, until the subscription has returned all
/// events of the log. The subscription keeps its place in the log privately,
/// and it returns each event one time.
///
/// A subscription returns each event of the log, of each kind and with each
/// tag. It has no filter, so the application ignores the events that it does
/// not handle.
///
/// # Acknowledgment
///
/// [`next`] moves the place only in the memory of the process. After the
/// application has handled the events, it calls [`acknowledge`]. The log then
/// saves the place under the name of the subscription. A later subscription
/// with the same name continues after the acknowledged events. If the store
/// of the log keeps its data after the process stops, this is also true after
/// a restart.
///
/// If the process stops before the acknowledgment, the next subscription
/// returns the same events again. Thus the application gets each event one
/// time or more, and it must accept an event that it has handled before.
///
/// A subscription starts at the beginning of the log only if the log has no
/// saved place for its name. This is the case until a subscription with this
/// name acknowledges an event.
///
/// # Names
///
/// Two subscriptions with different names do not change each other. Do not
/// use two subscriptions with the same name at the same time. Each one saves
/// its own place under the name, so the last acknowledgment replaces the
/// other.
///
/// [`Log`]: crate::Log
/// [`Log::subscribe`]: crate::Log::subscribe
/// [`acknowledge`]: Subscription::acknowledge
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
/// let mut subscription = log.subscribe("accounts");
/// let first = subscription.next().await?;
/// subscription.acknowledge().await?;
/// drop(subscription);
///
/// let mut subscription = log.subscribe("accounts");
/// let second = subscription.next().await?;
///
/// assert_eq!(
///     first.map(|recorded| recorded.event().kind().get().to_owned()),
///     Some("account.opened".to_owned())
/// );
/// assert_eq!(
///     second.map(|recorded| recorded.event().kind().get().to_owned()),
///     Some("account.closed".to_owned())
/// );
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

    /// Saves the place after the last event that [`next`] returned
    ///
    /// Call this function after the application has handled the events. A
    /// later subscription with the same name then continues after these
    /// events. One call acknowledges every event that the subscription has
    /// returned, so the application can handle several events before it
    /// calls the function.
    ///
    /// The function changes nothing if the subscription has returned no
    /// event after its last successful acknowledgment. Thus an application
    /// can call it after a call to [`next`] that returned `None`.
    ///
    /// [`next`]: Subscription::next
    ///
    /// # Errors
    ///
    /// Returns an [`AcknowledgeEventsError`] if the store cannot save the
    /// place. The subscription then keeps its place, so a later call tries to
    /// save it again.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Event, Log};
    ///
    /// # fn apply(event: &Event) {}
    /// # async fn example(log: Log) -> Result<(), Box<dyn std::error::Error>> {
    /// let mut subscription = log.subscribe("accounts");
    ///
    /// while let Some(recorded) = subscription.next().await? {
    ///     apply(recorded.event());
    ///     subscription.acknowledge().await?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn acknowledge(&mut self) -> Result<(), AcknowledgeEventsError> {
        self.reader.acknowledge().await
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
    /// The function does not save the place of the subscription. Call
    /// [`acknowledge`] for that.
    ///
    /// [`acknowledge`]: Subscription::acknowledge
    ///
    /// # Errors
    ///
    /// Returns a [`ReadEventError`] if the store cannot read the next event.
    /// The subscription then keeps its place, so the next call tries to read
    /// the same event again.
    ///
    /// The subscription also keeps its place if the caller drops the future
    /// before it completes, such as after a timeout.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::memory::Store;
    /// use evan::{Event, Log, RecordedEvent};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let log = Log::new(Store::new());
    /// let mut subscription = log.subscribe("accounts");
    ///
    /// assert_eq!(subscription.next().await?, None);
    ///
    /// let event = Event::builder().kind("account.opened").payload(b"{}").build();
    /// log.append(event.clone()).await?;
    ///
    /// let next = subscription.next().await?.map(RecordedEvent::into_event);
    ///
    /// assert_eq!(next, Some(event));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn next(&mut self) -> Result<Option<RecordedEvent>, ReadEventError> {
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
    use crate::{AcknowledgeEventsError, Event, Log, ReadEventError, RecordedEvent};

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn kind(recorded: Option<&RecordedEvent>) -> Option<&str> {
        recorded.map(|recorded| recorded.event().kind().get())
    }

    fn acknowledge_variant(error: &AcknowledgeEventsError) -> &'static str {
        match error {
            AcknowledgeEventsError::StoreUnavailable { .. } => "store unavailable",
            AcknowledgeEventsError::StoreFailed { .. } => "store failed",
        }
    }

    fn variant(error: &ReadEventError) -> &'static str {
        match error {
            ReadEventError::StoreUnavailable { .. } => "store unavailable",
            ReadEventError::StoreFailed { .. } => "store failed",
        }
    }

    #[test]
    fn acknowledge_saves_the_place_in_the_store() {
        let log = Log::new(Store::new());
        block_on(log.append(event("account.opened"))).expect("append should succeed");
        block_on(log.append(event("account.closed"))).expect("append should succeed");
        let mut subscription = log.subscribe("reader");
        block_on(subscription.next()).expect("next should succeed");

        block_on(subscription.acknowledge()).expect("acknowledge should succeed");
        let next = block_on(log.subscribe("reader").next()).expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.closed"));
    }

    #[test]
    fn acknowledge_with_unavailable_store_returns_the_error_of_the_store() {
        let mut subscription = Log::new(Offline).subscribe("reader");

        let error = block_on(subscription.acknowledge()).expect_err("acknowledge should fail");

        assert_eq!(acknowledge_variant(&error), "store unavailable");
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
        let mut subscription = log.subscribe("reader");

        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
    }

    #[test]
    fn next_with_unavailable_store_returns_the_error_of_the_store() {
        let mut subscription = Log::new(Offline).subscribe("reader");

        let error = block_on(subscription.next()).expect_err("next should fail");

        assert_eq!(variant(&error), "store unavailable");
    }
}
