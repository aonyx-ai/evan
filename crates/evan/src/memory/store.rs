//! The store that keeps the events of a log in memory

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use async_trait::async_trait;

use super::guard::Guard;
use super::reader::Reader;
use crate::{
    AppendEventError, AppendOutcome, Event, EventId, FindEventError, Query, RecordedEvent,
    SelectEventsError, Selection, SubscriptionName,
};

/// A store that keeps the events of a log in the memory of the process
///
/// Give the store to [`Log::new`] to get a log. The store never returns an
/// error. An append and a read still return a `Result`, so that the code of
/// an application is the same for each store.
///
/// A `Store` is a handle. A clone is cheap, and each clone refers to the same
/// events. Thus two logs that have clones of one store contain the same
/// events. A mutex inside the store puts the appends in one order. No
/// function keeps the mutex locked across an `.await`.
///
/// The store keeps every event until the last handle, the last log, the last
/// subscription, and the last selection are dropped. It has no limit on the
/// number of events. If
/// a thread panics while it appends or reads, the store stays usable for the
/// other threads, and it keeps all recorded events.
///
/// The store also keeps the place that each subscription saves under its
/// name. Thus a later subscription with the same name continues at the saved
/// place. The places are lost with the events when the process stops.
///
/// The store gives each event the time of its append, from the clock of the
/// system.
///
/// An append through a [`Selection`] holds the mutex of the appends while it
/// compares the newer events with the query. Thus no other append can record
/// an event between this check and the record.
///
/// [`Log::new`]: crate::Log::new
/// [`Selection`]: crate::Selection
///
/// # Examples
///
/// ```
/// use evan::memory::Store;
/// use evan::{Event, Log};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let log = Log::new(Store::new());
///
/// log.append(Event::builder().kind("account.opened").payload(b"{}").build())
///     .await?;
///
/// let mut subscription = log.subscribe("accounts");
///
/// assert!(subscription.next().await?.is_some());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Default)]
pub struct Store {
    /// The recorded events, in the order of recording
    events: Arc<Mutex<Vec<RecordedEvent>>>,

    /// The ids of the recorded events
    ///
    /// An append holds this lock while it records its event. Thus two appends
    /// of the same event cannot both record it.
    ids: Arc<Mutex<HashSet<EventId>>>,

    /// The saved place of each subscription, as the index of its next event
    places: Arc<Mutex<HashMap<SubscriptionName, usize>>>,
}

impl Store {
    /// Creates an empty store
    ///
    /// Each call creates a different store. To share a store, clone the
    /// handle.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Log;
    /// use evan::memory::Store;
    ///
    /// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
    /// let log = Log::new(Store::new());
    ///
    /// assert!(log.subscribe("accounts").next().await?.is_none());
    /// # Ok(())
    /// # }
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an event at the end of the store if no event from an index
    /// on agrees with a query
    ///
    /// If the store already holds an event with the same id, the function
    /// records nothing and reports that the store contains the event. This
    /// check comes first.
    ///
    /// The function holds the lock of the appends from the check to the
    /// record. Thus no other append can record an event between the two.
    pub(super) fn append_unless_selected(
        &self,
        event: Event,
        query: &Query,
        from_index: usize,
    ) -> AppendOutcome {
        let mut ids = lock(&self.ids);
        if ids.contains(&event.id()) {
            return AppendOutcome::Recorded;
        }

        let mut events = lock(&self.events);
        let outdated = events
            .iter()
            .skip(from_index)
            .any(|recorded| query.selects(recorded.event()));
        if outdated {
            return AppendOutcome::SelectionOutdated;
        }
        ids.insert(event.id());
        events.push(recorded_now(event));

        AppendOutcome::Recorded
    }

    /// Returns a copy of the event at an index of the store, if it exists
    pub(super) fn event_at(&self, index: usize) -> Option<RecordedEvent> {
        lock(&self.events).get(index).cloned()
    }

    /// Returns the place that is saved under a name
    ///
    /// The place is the index of the next event. If no place is saved under
    /// the name, the function returns the index of the first event.
    pub(super) fn place(&self, name: &SubscriptionName) -> usize {
        lock(&self.places).get(name).copied().unwrap_or(0)
    }

    /// Saves a place under a name and replaces the place that was there
    pub(super) fn save_place(&self, name: SubscriptionName, next_index: usize) {
        lock(&self.places).insert(name, next_index);
    }

    /// Returns copies of the events that a query selects, and the index
    /// after the last event of the store
    ///
    /// The function reads both under one lock. Thus an event that the store
    /// records later has the returned index or a higher one.
    fn selected(&self, query: &Query) -> (Vec<RecordedEvent>, usize) {
        let events = lock(&self.events);
        let selected = events
            .iter()
            .filter(|recorded| query.selects(recorded.event()))
            .cloned()
            .collect();

        (selected, events.len())
    }
}

#[async_trait]
impl crate::Store for Store {
    /// Records an event at the end of the store
    ///
    /// If the store already holds an event with the same id, the function
    /// records nothing. The function locks the store for a short time and
    /// does not wait for anything else. It always returns `Ok`.
    async fn append(&self, event: Event) -> Result<(), AppendEventError> {
        let mut ids = lock(&self.ids);

        if ids.insert(event.id()) {
            lock(&self.events).push(recorded_now(event));
        }

        Ok(())
    }

    /// Returns the event with an id, if the store holds it
    ///
    /// The function compares the id with each event of the store while it
    /// holds the mutex, so it takes longer in a large log. It does not wait
    /// for anything else, and it always returns `Ok`.
    async fn find(&self, id: EventId) -> Result<Option<RecordedEvent>, FindEventError> {
        let events = lock(&self.events);
        let found = events
            .iter()
            .find(|recorded| recorded.event().id() == id)
            .cloned();

        Ok(found)
    }

    /// Returns a reader that starts at the place saved under a name
    ///
    /// The reader takes the saved place in this call.
    fn reader(&self, name: SubscriptionName) -> Box<dyn crate::Reader> {
        Box::new(Reader::builder().store(self.clone()).name(name).build())
    }

    /// Returns the events that a query selects, with a guard for an append
    ///
    /// The function locks the store for a short time and does not wait for
    /// anything else. It always returns `Ok`.
    async fn select(&self, query: &Query) -> Result<Selection, SelectEventsError> {
        let (events, next_index) = self.selected(query);
        let guard = Guard::builder()
            .store(self.clone())
            .query(query.clone())
            .next_index(next_index)
            .build();

        Ok(Selection::builder().events(events).guard(guard).build())
    }
}

/// Locks a part of the store
///
/// If a thread panicked while it held the lock, the mutex is poisoned. This
/// function then takes the lock all the same, because the data is still
/// valid. A thread holds a lock only for one short step: to push, clone, or
/// compare events, or to read or replace one place. A clone, a comparison,
/// or a read does not change the data. `Vec::push` reserves space before it
/// writes the event, and `HashMap::insert` reserves space before it writes
/// the place. Thus a panic in one of these steps leaves the data as it was
/// before the step.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Returns an event as the store records it, with the time of the clock of
/// the system as its time of recording
///
/// Each append of the store records an event with this function.
fn recorded_now(event: Event) -> RecordedEvent {
    RecordedEvent::builder()
        .event(event)
        .recorded_at(SystemTime::now())
        .build()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::SystemTime;

    use super::Store;
    use crate::executor::block_on;
    use crate::{Event, EventId, Kind, Log, Query, QueryItem, RecordedEvent, Subscription, Tag};

    /// The number of threads that append at the same time
    const THREADS: usize = 8;

    /// The number of events that each thread appends
    const EVENTS_PER_THREAD: usize = 100;

    /// Metadata that is not valid UTF-8
    const METADATA: [u8; 3] = [0xff, 0x00, 0x80];

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn event_with_metadata() -> Event {
        Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .metadata(&METADATA)
            .build()
    }

    fn metadata(recorded: Option<&RecordedEvent>) -> Option<&[u8]> {
        recorded.map(|recorded| recorded.event().metadata().get())
    }

    fn kind(recorded: Option<&RecordedEvent>) -> Option<&str> {
        recorded.map(|recorded| recorded.event().kind().get())
    }

    fn kinds_by_thread() -> Vec<Vec<String>> {
        (0..THREADS)
            .map(|thread| {
                (0..EVENTS_PER_THREAD)
                    .map(|index| format!("thread-{thread}.event-{index:03}"))
                    .collect()
            })
            .collect()
    }

    fn append_from_several_threads(log: &Log) {
        let start = Barrier::new(THREADS);
        let start = &start;

        thread::scope(|scope| {
            for kinds in kinds_by_thread() {
                scope.spawn(move || {
                    start.wait();

                    for kind in kinds {
                        block_on(log.append(event(&kind))).expect("append should succeed");
                    }
                });
            }
        });
    }

    fn remaining_kinds(subscription: &mut Subscription) -> Vec<String> {
        let mut kinds = Vec::new();

        while let Some(recorded) = block_on(subscription.next()).expect("next should succeed") {
            kinds.push(recorded.event().kind().get().to_owned());
        }

        kinds
    }

    fn kinds_while_appending(
        subscription: &mut Subscription,
        appending: &AtomicBool,
    ) -> Vec<String> {
        let mut kinds = Vec::new();

        while appending.load(Ordering::Acquire) {
            kinds.extend(remaining_kinds(subscription));
            thread::yield_now();
        }
        kinds.extend(remaining_kinds(subscription));

        kinds
    }

    fn kinds_of_thread(kinds: &[String], thread: usize) -> Vec<String> {
        let prefix = format!("thread-{thread}.");

        kinds
            .iter()
            .filter(|kind| kind.starts_with(&prefix))
            .cloned()
            .collect()
    }

    #[test]
    fn append_from_several_threads_gives_each_subscription_the_same_order() {
        let log = Log::new(Store::new());
        let mut first = log.subscribe("first");
        let mut second = log.subscribe("second");

        append_from_several_threads(&log);
        let first = remaining_kinds(&mut first);
        let second = remaining_kinds(&mut second);

        assert_eq!(first, second);
    }

    #[test]
    fn append_from_several_threads_keeps_the_order_of_each_thread() {
        let log = Log::new(Store::new());

        append_from_several_threads(&log);
        let kinds = remaining_kinds(&mut log.subscribe("reader"));
        let kinds: Vec<Vec<String>> = (0..THREADS)
            .map(|thread| kinds_of_thread(&kinds, thread))
            .collect();

        assert_eq!(kinds, kinds_by_thread());
    }

    #[test]
    fn append_from_several_threads_records_every_event() {
        let log = Log::new(Store::new());
        let mut expected = kinds_by_thread().concat();
        expected.sort();

        append_from_several_threads(&log);
        let mut kinds = remaining_kinds(&mut log.subscribe("reader"));
        kinds.sort();

        assert_eq!(kinds, expected);
    }

    #[test]
    #[expect(
        deprecated,
        reason = "The test reads the time, and the type of the time is not stable yet."
    )]
    fn append_gives_the_event_the_time_of_the_append() {
        let log = Log::new(Store::new());
        let event = event("account.opened");
        let id = event.id();
        let before = SystemTime::now();

        block_on(log.append(event)).expect("append should succeed");
        let after = SystemTime::now();
        let recorded_at = block_on(log.find(id))
            .expect("find should succeed")
            .and_then(|event| event.recorded_at());

        assert!(recorded_at.is_some_and(|time| (before..=after).contains(&time)));
    }

    #[test]
    fn append_of_recorded_event_keeps_the_time_of_the_first_append() {
        let log = Log::new(Store::new());
        let event = event("account.opened");
        let id = event.id();
        block_on(log.append(event.clone())).expect("append should succeed");
        let first = block_on(log.find(id)).expect("find should succeed");

        block_on(log.append(event)).expect("append should succeed");
        let second = block_on(log.find(id)).expect("find should succeed");

        assert_eq!(second, first);
    }

    #[test]
    fn append_of_recorded_event_records_nothing() {
        let log = Log::new(Store::new());
        let event = event("account.opened");
        block_on(log.append(event.clone())).expect("append should succeed");

        block_on(log.append(event)).expect("append should succeed");
        let kinds = remaining_kinds(&mut log.subscribe("reader"));

        assert_eq!(kinds, ["account.opened"]);
    }

    #[test]
    fn append_of_recorded_event_with_other_metadata_keeps_the_first_metadata() {
        let log = Log::new(Store::new());
        let first = event_with_metadata();
        let id = first.id();
        let second = Event::builder()
            .id(id)
            .kind("account.opened")
            .payload(Vec::new())
            .metadata(b"other")
            .build();
        block_on(log.append(first)).expect("append should succeed");

        block_on(log.append(second)).expect("append should succeed");
        let found = block_on(log.find(id)).expect("find should succeed");

        assert_eq!(metadata(found.as_ref()), Some(METADATA.as_slice()));
    }

    #[test]
    fn append_of_second_event_with_equal_kind_and_payload_records_both() {
        let log = Log::new(Store::new());
        block_on(log.append(event("account.opened"))).expect("append should succeed");

        block_on(log.append(event("account.opened"))).expect("append should succeed");
        let kinds = remaining_kinds(&mut log.subscribe("reader"));

        assert_eq!(kinds, ["account.opened", "account.opened"]);
    }

    #[test]
    fn append_records_an_equal_event() {
        let log = Log::new(Store::new());
        let event = Event::builder()
            .kind("account.opened")
            .tags([Tag::new("account:123"), Tag::new("user:ada")])
            .payload(br#"{"owner":"Ada"}"#)
            .build();

        block_on(log.append(event.clone())).expect("append should succeed");
        let next = block_on(log.subscribe("reader").next())
            .expect("next should succeed")
            .map(RecordedEvent::into_event);

        assert_eq!(next, Some(event));
    }

    #[test]
    fn append_while_a_subscription_reads_gives_it_the_order_of_a_later_subscription() {
        let log = Log::new(Store::new());
        let mut reader = log.subscribe("reader");
        let appending = AtomicBool::new(true);

        let during = thread::scope(|scope| {
            let reader = scope.spawn(|| kinds_while_appending(&mut reader, &appending));
            append_from_several_threads(&log);
            appending.store(false, Ordering::Release);

            reader.join()
        })
        .expect("the thread that reads should not panic");
        let after = remaining_kinds(&mut log.subscribe("reader"));

        assert_eq!(during, after);
    }

    #[test]
    fn append_with_metadata_gives_a_subscription_the_same_bytes() {
        let log = Log::new(Store::new());

        block_on(log.append(event_with_metadata())).expect("append should succeed");
        let next = block_on(log.subscribe("reader").next()).expect("next should succeed");

        assert_eq!(metadata(next.as_ref()), Some(METADATA.as_slice()));
    }

    #[test]
    fn clone_refers_to_the_same_events() {
        let store = Store::new();
        let log = Log::new(store.clone());
        let clone = Log::new(store);

        block_on(clone.append(event("account.opened"))).expect("append should succeed");
        let first = block_on(log.subscribe("reader").next()).expect("next should succeed");

        assert_eq!(kind(first.as_ref()), Some("account.opened"));
    }

    #[test]
    fn find_of_event_with_metadata_returns_the_same_bytes() {
        let log = Log::new(Store::new());
        let event = event_with_metadata();
        let id = event.id();
        block_on(log.append(event)).expect("append should succeed");

        let found = block_on(log.find(id)).expect("find should succeed");

        assert_eq!(metadata(found.as_ref()), Some(METADATA.as_slice()));
    }

    #[test]
    fn find_of_recorded_event_returns_an_equal_event() {
        let log = Log::new(Store::new());
        let opened = Event::builder()
            .kind("account.opened")
            .tags([Tag::new("account:123"), Tag::new("user:ada")])
            .payload(br#"{"owner":"Ada"}"#)
            .build();
        block_on(log.append(event("account.closed"))).expect("append should succeed");
        block_on(log.append(opened.clone())).expect("append should succeed");

        let found = block_on(log.find(opened.id()))
            .expect("find should succeed")
            .map(RecordedEvent::into_event);

        assert_eq!(found, Some(opened));
    }

    #[test]
    fn find_of_unknown_id_returns_none() {
        let log = Log::new(Store::new());
        block_on(log.append(event("account.opened"))).expect("append should succeed");

        let found = block_on(log.find(EventId::random())).expect("find should succeed");

        assert_eq!(found, None);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Store>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Store>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Store>();
    }

    #[test]
    fn new_returns_a_different_store_for_each_call() {
        let first = Log::new(Store::new());
        let second = Log::new(Store::new());

        block_on(first.append(event("account.opened"))).expect("append should succeed");
        let next = block_on(second.subscribe("reader").next()).expect("next should succeed");

        assert_eq!(next, None);
    }

    #[test]
    fn select_of_event_with_metadata_returns_the_same_bytes() {
        let log = Log::new(Store::new());
        block_on(log.append(event_with_metadata())).expect("append should succeed");
        let query = Query::any_of([QueryItem::builder()
            .kinds([Kind::new("account.opened")])
            .build()]);

        let selection = block_on(log.select(&query)).expect("select should succeed");

        assert_eq!(
            metadata(selection.events().first()),
            Some(METADATA.as_slice())
        );
    }

    #[test]
    #[expect(
        deprecated,
        reason = "The test reads the time, and the type of the time is not stable yet."
    )]
    fn select_of_recorded_event_returns_its_time() {
        let log = Log::new(Store::new());
        let before = SystemTime::now();
        block_on(log.append(event("account.opened"))).expect("append should succeed");
        let after = SystemTime::now();
        let query = Query::any_of([QueryItem::builder()
            .kinds([Kind::new("account.opened")])
            .build()]);

        let selection = block_on(log.select(&query)).expect("select should succeed");
        let times: Vec<Option<SystemTime>> = selection
            .events()
            .iter()
            .map(RecordedEvent::recorded_at)
            .collect();

        assert!(matches!(times[..], [Some(time)] if (before..=after).contains(&time)));
    }
}
