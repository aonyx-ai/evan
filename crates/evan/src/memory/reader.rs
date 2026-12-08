//! The reader that returns the events of a store in memory

use async_trait::async_trait;
use bon::bon;

use super::Store;
use crate::{AcknowledgeEventsError, ReadEventError, RecordedEvent, SubscriptionName};

/// The reader of a [`Store`], which returns its events in the order of
/// recording
///
/// A reader keeps the store alive, and it holds the index of its next event.
/// It returns a copy of each event, so the store keeps the event for the
/// other readers.
#[derive(Debug)]
pub(super) struct Reader {
    /// The store that the reader reads
    store: Store,

    /// The name under which the store keeps the place of the reader
    name: SubscriptionName,

    /// The index of the event that the next call to `next` returns
    next_index: usize,

    /// The place that the next call to `acknowledge` saves
    ///
    /// The value is `None` while the reader has returned no event after its
    /// last acknowledgment. Then the reader has no place to save.
    unacknowledged: Option<usize>,
}

#[bon]
impl Reader {
    /// Creates a reader at the place that a store keeps for a name
    #[builder]
    pub(super) fn new(store: Store, name: SubscriptionName) -> Self {
        let next_index = store.place(&name);

        Self {
            store,
            name,
            next_index,
            unacknowledged: None,
        }
    }
}

#[async_trait]
impl crate::Reader for Reader {
    /// Saves the place of the reader in the store, under its name
    ///
    /// If the reader has no place to save, the function does not change the
    /// store. If not, it locks the store for a short time and does not wait
    /// for anything else. It always returns `Ok`.
    async fn acknowledge(&mut self) -> Result<(), AcknowledgeEventsError> {
        let Some(next_index) = self.unacknowledged.take() else {
            return Ok(());
        };
        self.store.save_place(self.name.clone(), next_index);

        Ok(())
    }

    /// Returns the next event of the store, or `None` when no event is left
    ///
    /// The function locks the store for a short time and does not wait for
    /// anything else. It always returns `Ok`.
    async fn next(&mut self) -> Result<Option<RecordedEvent>, ReadEventError> {
        let Some(event) = self.store.event_at(self.next_index) else {
            return Ok(None);
        };
        self.next_index += 1;
        self.unacknowledged = Some(self.next_index);

        Ok(Some(event))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::time::SystemTime;

    use super::Reader;
    use crate::executor::block_on;
    use crate::memory::Store;
    use crate::{Event, Log, RecordedEvent, Subscription};

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn kind(recorded: Option<&RecordedEvent>) -> Option<&str> {
        recorded.map(|recorded| recorded.event().kind().get())
    }

    fn kinds(events: &[RecordedEvent]) -> Vec<&str> {
        events
            .iter()
            .map(|recorded| recorded.event().kind().get())
            .collect()
    }

    fn append(log: &Log, kind: &str) {
        block_on(log.append(event(kind))).expect("append should succeed");
    }

    fn remaining(subscription: &mut Subscription) -> Vec<RecordedEvent> {
        let mut events = Vec::new();

        while let Some(event) = block_on(subscription.next()).expect("next should succeed") {
            events.push(event);
        }

        events
    }

    fn acknowledge(subscription: &mut Subscription) {
        block_on(subscription.acknowledge()).expect("acknowledge should succeed");
    }

    #[test]
    fn acknowledge_after_empty_read_keeps_a_place_that_was_saved_later() {
        let log = Log::new(Store::new());
        let mut stale = log.subscribe("reader");
        block_on(stale.next()).expect("next should succeed");
        append(&log, "account.opened");
        let mut subscription = log.subscribe("reader");
        block_on(subscription.next()).expect("next should succeed");
        acknowledge(&mut subscription);

        acknowledge(&mut stale);
        let events = remaining(&mut log.subscribe("reader"));

        assert_eq!(events, []);
    }

    #[test]
    fn acknowledge_after_next_lets_a_later_subscription_continue_after_the_event() {
        let log = Log::new(Store::new());
        append(&log, "account.opened");
        append(&log, "account.closed");
        let mut subscription = log.subscribe("reader");
        block_on(subscription.next()).expect("next should succeed");

        acknowledge(&mut subscription);
        let events = remaining(&mut log.subscribe("reader"));

        assert_eq!(kinds(&events), ["account.closed"]);
    }

    #[test]
    fn acknowledge_before_next_keeps_the_saved_place() {
        let log = Log::new(Store::new());
        append(&log, "account.opened");
        append(&log, "account.closed");
        let mut subscription = log.subscribe("reader");
        block_on(subscription.next()).expect("next should succeed");
        acknowledge(&mut subscription);

        acknowledge(&mut log.subscribe("reader"));
        let events = remaining(&mut log.subscribe("reader"));

        assert_eq!(kinds(&events), ["account.closed"]);
    }

    #[test]
    fn acknowledge_on_one_name_keeps_the_place_of_another_name() {
        let log = Log::new(Store::new());
        append(&log, "account.opened");
        let mut subscription = log.subscribe("first");
        block_on(subscription.next()).expect("next should succeed");

        acknowledge(&mut subscription);
        let events = remaining(&mut log.subscribe("second"));

        assert_eq!(kinds(&events), ["account.opened"]);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Reader>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Reader>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Reader>();
    }

    #[test]
    fn next_after_caught_up_and_append_returns_the_new_event() {
        let log = Log::new(Store::new());
        let mut subscription = log.subscribe("reader");
        append(&log, "account.opened");
        remaining(&mut subscription);

        append(&log, "account.closed");
        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.closed"));
    }

    #[test]
    fn next_after_caught_up_returns_none() {
        let log = Log::new(Store::new());
        let mut subscription = log.subscribe("reader");
        append(&log, "account.opened");
        remaining(&mut subscription);

        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(next, None);
    }

    #[test]
    fn next_on_empty_log_returns_none() {
        let log = Log::new(Store::new());
        let mut subscription = log.subscribe("reader");

        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(next, None);
    }

    #[test]
    fn next_on_second_subscription_returns_events_that_the_first_returned() {
        let log = Log::new(Store::new());
        append(&log, "account.opened");
        append(&log, "account.closed");
        let mut first = log.subscribe("first");
        let mut second = log.subscribe("second");
        remaining(&mut first);

        let events = remaining(&mut second);

        assert_eq!(kinds(&events), ["account.opened", "account.closed"]);
    }

    #[test]
    fn next_on_subscription_created_before_append_returns_the_event() {
        let log = Log::new(Store::new());
        let mut subscription = log.subscribe("reader");

        append(&log, "account.opened");
        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
    }

    #[test]
    fn next_on_subscription_without_acknowledgment_returns_the_events_again() {
        let log = Log::new(Store::new());
        append(&log, "account.opened");
        append(&log, "account.closed");
        remaining(&mut log.subscribe("reader"));

        let events = remaining(&mut log.subscribe("reader"));

        assert_eq!(kinds(&events), ["account.opened", "account.closed"]);
    }

    #[test]
    fn next_returns_each_event_once() {
        let log = Log::new(Store::new());
        let mut subscription = log.subscribe("reader");
        append(&log, "account.opened");
        block_on(subscription.next()).expect("next should succeed");

        append(&log, "account.renamed");
        append(&log, "account.closed");
        let events = remaining(&mut subscription);

        assert_eq!(kinds(&events), ["account.renamed", "account.closed"]);
    }

    #[test]
    fn next_returns_events_in_the_order_of_recording() {
        let log = Log::new(Store::new());
        append(&log, "account.opened");
        append(&log, "account.renamed");
        append(&log, "account.closed");
        let mut subscription = log.subscribe("reader");

        let events = remaining(&mut subscription);

        assert_eq!(
            kinds(&events),
            ["account.opened", "account.renamed", "account.closed"]
        );
    }

    #[test]
    #[expect(
        deprecated,
        reason = "The test reads the time, and the type of the time is not stable yet."
    )]
    fn next_returns_the_event_with_its_time() {
        let log = Log::new(Store::new());
        let before = SystemTime::now();
        append(&log, "account.opened");
        let after = SystemTime::now();
        let mut subscription = log.subscribe("reader");

        let recorded_at = block_on(subscription.next())
            .expect("next should succeed")
            .and_then(|event| event.recorded_at());

        assert!(recorded_at.is_some_and(|time| (before..=after).contains(&time)));
    }
}
