//! The handle of an event log

use std::sync::Arc;

use crate::{AppendEventError, Event, Store, Subscription};

/// An event log that records events and returns them in the order of
/// recording
///
/// The log records each event at the end of the log. The order of the log is
/// the order of recording. Evan does not sort the events again, and it makes
/// no claim about the time at which an event occurred. If two tasks append at
/// the same time, the log records one event first, and each subscription
/// returns the two events in that same order.
///
/// A log keeps its events in a [`Store`], and the store decides where the
/// events are. The application chooses the store when it creates the log. All
/// other code uses the log in the same way with each store. Thus a test can
/// use the store in [`memory`], and the same code runs on a database later.
///
/// A `Log` is a handle. A clone is cheap, and each clone refers to the same
/// store. Thus you can give a clone to each task or thread that appends or
/// reads.
///
/// [`memory`]: crate::memory
///
/// # Examples
///
/// ```
/// use evan::memory::Store;
/// use evan::{Event, Log};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let log = Log::new(Store::new());
/// let writer = log.clone();
///
/// writer
///     .append(Event::builder().kind("account.opened").payload(b"{}").build())
///     .await?;
///
/// let mut subscription = log.subscribe();
///
/// assert!(subscription.next().await?.is_some());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct Log {
    /// The store that keeps the events of the log
    store: Arc<dyn Store>,
}

impl Log {
    /// Creates a log that keeps its events in a store
    ///
    /// The function does not call the store. If the store holds events
    /// already, the log contains them.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Log;
    /// use evan::memory::Store;
    ///
    /// let log = Log::new(Store::new());
    /// ```
    pub fn new(store: impl Store + 'static) -> Self {
        Self {
            store: Arc::new(store),
        }
    }

    /// Records an event at the end of the log
    ///
    /// After this function returns `Ok`, each subscription of the log can
    /// return the event. This includes a subscription that existed before the
    /// call.
    ///
    /// # Errors
    ///
    /// Returns an [`AppendEventError`] if the store cannot record the event.
    /// An error does not prove that the log did not record the event.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{AppendEventError, Event, Log};
    ///
    /// # async fn example(log: Log) -> Result<(), AppendEventError> {
    /// let event = Event::builder().kind("account.opened").payload(b"{}").build();
    ///
    /// log.append(event).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn append(&self, event: Event) -> Result<(), AppendEventError> {
        self.store.append(event).await
    }

    /// Returns a subscription that starts at the beginning of the log
    ///
    /// The subscription returns every event of the log, also the events that
    /// were recorded before this call. Each subscription keeps its own place in
    /// the log, so two subscriptions do not change each other. The function
    /// does not wait for the store.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Log, ReadEventError};
    ///
    /// async fn recorded_kinds(log: &Log) -> Result<Vec<String>, ReadEventError> {
    ///     let mut subscription = log.subscribe();
    ///     let mut kinds = Vec::new();
    ///
    ///     while let Some(event) = subscription.next().await? {
    ///         kinds.push(event.kind().get().to_owned());
    ///     }
    ///
    ///     Ok(kinds)
    /// }
    /// ```
    pub fn subscribe(&self) -> Subscription {
        Subscription::new(self.store.reader())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Log;
    use crate::executor::block_on;
    use crate::memory::Store;
    use crate::store::offline::Offline;
    use crate::{AppendEventError, Event};

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn variant(error: &AppendEventError) -> &'static str {
        match error {
            AppendEventError::StoreUnavailable { .. } => "store unavailable",
            AppendEventError::StoreFailed { .. } => "store failed",
        }
    }

    #[test]
    fn append_records_the_event_in_the_store() {
        let store = Store::new();
        let log = Log::new(store.clone());

        block_on(log.append(event("account.opened"))).expect("append should succeed");
        let next = block_on(Log::new(store).subscribe().next()).expect("next should succeed");

        assert_eq!(next, Some(event("account.opened")));
    }

    #[test]
    fn append_with_unavailable_store_returns_the_error_of_the_store() {
        let log = Log::new(Offline);

        let error = block_on(log.append(event("account.opened"))).expect_err("append should fail");

        assert_eq!(variant(&error), "store unavailable");
    }

    #[test]
    fn clone_refers_to_the_same_events() {
        let log = Log::new(Store::new());
        let clone = log.clone();

        block_on(clone.append(event("account.opened"))).expect("append should succeed");
        let next = block_on(log.subscribe().next()).expect("next should succeed");

        assert_eq!(next, Some(event("account.opened")));
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Log>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Log>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Log>();
    }
}
