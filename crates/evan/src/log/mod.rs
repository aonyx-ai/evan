//! The handle of an event log

use std::sync::Arc;

use crate::{
    AppendEventError, Event, EventId, FindEventError, Query, RecordedEvent, SelectEventsError,
    Selection, Store, Subscription, SubscriptionName,
};

/// An event log that records events and returns them in the order of
/// recording
///
/// The log records each event at the end of the log. The order of the log is
/// the order of recording. Evan does not sort the events again, and it makes
/// no claim about the time at which an event occurred. If two tasks append at
/// the same time, the log records one event first, and each subscription
/// returns the two events in that same order.
///
/// A log has four functions. [`append`] records an event. [`subscribe`]
/// creates a [`Subscription`], which returns each event in the order of the
/// log. [`select`] reads the events that a [`Query`] selects into a
/// [`Selection`], which guards a decision of the application. [`find`]
/// returns the one event that has a given id.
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
/// [`append`]: Log::append
/// [`find`]: Log::find
/// [`memory`]: crate::memory
/// [`select`]: Log::select
/// [`subscribe`]: Log::subscribe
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
/// let mut subscription = log.subscribe("accounts");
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
    /// The log records an event with a given id only one time. If the log
    /// already contains an event with the id of this event, the function
    /// records nothing and returns `Ok`.
    ///
    /// The function does not look at the other events of the log. To record
    /// an event only while a decision is still correct, use [`select`] and
    /// [`Selection::append`].
    ///
    /// [`select`]: Log::select
    ///
    /// # Errors
    ///
    /// Returns an [`AppendEventError`] if the store cannot record the event.
    /// An error does not prove that the log did not record the event. To make
    /// sure that the log contains the event, append a clone of it again.
    ///
    /// The same is true if the caller drops the future before it completes,
    /// such as after a timeout. The log can then contain the event.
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

    /// Returns the event with an id, if the log holds it
    ///
    /// Use the function when the application kept only the id of an event
    /// and needs the event again. An example is a message to a different
    /// process that holds only the id. The function returns a
    /// [`RecordedEvent`]. Its event is equal to the event that the
    /// application appended.
    ///
    /// `Ok(None)` tells that the log holds no event with the id.
    ///
    /// The function guards no decision. For a decision that depends on the
    /// events of the log, use [`select`] and [`Selection::append`].
    ///
    /// [`select`]: Log::select
    ///
    /// # Errors
    ///
    /// Returns a [`FindEventError`] if the store cannot look for the event.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::memory::Store;
    /// use evan::{Event, Log, RecordedEvent};
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let log = Log::new(Store::new());
    /// let opened = Event::builder().kind("account.opened").payload(b"{}").build();
    /// let id = opened.id();
    /// log.append(opened.clone()).await?;
    ///
    /// let found = log.find(id).await?.map(RecordedEvent::into_event);
    ///
    /// assert_eq!(found, Some(opened));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn find(&self, id: EventId) -> Result<Option<RecordedEvent>, FindEventError> {
        self.store.find(id).await
    }

    /// Returns the events that a query selects, as the log holds them now
    ///
    /// The result is a [`Selection`]. It contains the events that the query
    /// selects, in the order of recording, as the log held them at one moment
    /// of this call. Use it to make a decision that depends on these events.
    /// Then record the result with [`Selection::append`]. It records an
    /// event only if the log recorded no other selected event after this
    /// call.
    ///
    /// The function reads all selected events into memory. Thus give the
    /// query the tags that keep the selection small, such as the tag of one
    /// account.
    ///
    /// # Errors
    ///
    /// Returns a [`SelectEventsError`] if the store cannot read the events.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Kind, Log, Query, QueryItem, SelectEventsError, Tag};
    ///
    /// async fn is_open(log: &Log, account: &str) -> Result<bool, SelectEventsError> {
    ///     let account = QueryItem::builder()
    ///         .kinds([Kind::new("account.opened"), Kind::new("account.closed")])
    ///         .tags([Tag::new(format!("account:{account}"))])
    ///         .build();
    ///
    ///     let selection = log.select(&Query::any_of([account])).await?;
    ///     let last = selection.events().last();
    ///
    ///     Ok(last.is_some_and(|recorded| recorded.event().kind().get() == "account.opened"))
    /// }
    /// ```
    pub async fn select(&self, query: &Query) -> Result<Selection, SelectEventsError> {
        self.store.select(query).await
    }

    /// Returns a subscription that continues at the place saved under a name
    ///
    /// The log keeps one place for each name. [`Subscription::acknowledge`]
    /// saves this place. If no place is saved under the name, the
    /// subscription starts at the beginning of the log. It then returns every
    /// event, also the events that were recorded before this call.
    ///
    /// Give each part of the application that reads the log a name of its
    /// own. An example is the name of the table that this part builds.
    ///
    /// The function does not wait for the store. A store can read the saved
    /// place in this call, or in the first call to [`Subscription::next`].
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Log, ReadEventError};
    ///
    /// async fn recorded_kinds(log: &Log) -> Result<Vec<String>, ReadEventError> {
    ///     let mut subscription = log.subscribe("accounts");
    ///     let mut kinds = Vec::new();
    ///
    ///     while let Some(recorded) = subscription.next().await? {
    ///         kinds.push(recorded.event().kind().get().to_owned());
    ///     }
    ///
    ///     Ok(kinds)
    /// }
    /// ```
    pub fn subscribe(&self, name: impl Into<SubscriptionName>) -> Subscription {
        Subscription::new(self.store.reader(name.into()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Log;
    use crate::executor::block_on;
    use crate::memory::Store;
    use crate::store::offline::Offline;
    use crate::{
        AppendEventError, Event, EventId, FindEventError, Kind, Query, QueryItem, RecordedEvent,
        SelectEventsError,
    };

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn find_variant(error: &FindEventError) -> &'static str {
        match error {
            FindEventError::StoreUnavailable { .. } => "store unavailable",
            FindEventError::StoreFailed { .. } => "store failed",
        }
    }

    fn query() -> Query {
        Query::any_of([QueryItem::builder()
            .kinds([Kind::new("account.opened")])
            .build()])
    }

    fn select_variant(error: &SelectEventsError) -> &'static str {
        match error {
            SelectEventsError::StoreUnavailable { .. } => "store unavailable",
            SelectEventsError::StoreFailed { .. } => "store failed",
        }
    }

    fn kind(recorded: Option<&RecordedEvent>) -> Option<&str> {
        recorded.map(|recorded| recorded.event().kind().get())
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
        let next =
            block_on(Log::new(store).subscribe("reader").next()).expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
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
        let next = block_on(log.subscribe("reader").next()).expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
    }

    #[test]
    fn find_returns_the_event_of_the_store() {
        let store = Store::new();
        let log = Log::new(store.clone());
        let opened = event("account.opened");
        block_on(Log::new(store).append(opened.clone())).expect("append should succeed");

        let found = block_on(log.find(opened.id()))
            .expect("find should succeed")
            .map(RecordedEvent::into_event);

        assert_eq!(found, Some(opened));
    }

    #[test]
    fn find_with_unavailable_store_returns_the_error_of_the_store() {
        let log = Log::new(Offline);

        let error = block_on(log.find(EventId::random())).expect_err("find should fail");

        assert_eq!(find_variant(&error), "store unavailable");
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

    #[test]
    fn select_returns_the_events_of_the_store() {
        let store = Store::new();
        let log = Log::new(store.clone());
        let opened = event("account.opened");
        block_on(Log::new(store).append(opened.clone())).expect("append should succeed");

        let selection = block_on(log.select(&query())).expect("select should succeed");
        let events: Vec<&Event> = selection
            .events()
            .iter()
            .map(RecordedEvent::event)
            .collect();

        assert_eq!(events, [&opened]);
    }

    #[test]
    fn select_with_unavailable_store_returns_the_error_of_the_store() {
        let log = Log::new(Offline);

        let error = block_on(log.select(&query())).expect_err("select should fail");

        assert_eq!(select_variant(&error), "store unavailable");
    }
}
