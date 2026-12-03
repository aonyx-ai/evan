//! The reader that returns the events of a store in memory

use async_trait::async_trait;

use super::Store;
use crate::{Event, ReadEventError};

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

    /// The index of the event that the next call to `next` returns
    next_index: usize,
}

impl Reader {
    /// Creates a reader before the first event of a store
    pub(super) fn new(store: Store) -> Self {
        Self {
            store,
            next_index: 0,
        }
    }
}

#[async_trait]
impl crate::Reader for Reader {
    /// Returns the next event of the store, or `None` when no event is left
    ///
    /// The function locks the store for a short time and does not wait for
    /// anything else. It always returns `Ok`.
    async fn next(&mut self) -> Result<Option<Event>, ReadEventError> {
        let Some(event) = self.store.event_at(self.next_index) else {
            return Ok(None);
        };
        self.next_index += 1;

        Ok(Some(event))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Reader;
    use crate::executor::block_on;
    use crate::memory::Store;
    use crate::{Event, Log, Subscription};

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn append(log: &Log, kind: &str) {
        block_on(log.append(event(kind))).expect("append should succeed");
    }

    fn remaining(subscription: &mut Subscription) -> Vec<Event> {
        let mut events = Vec::new();

        while let Some(event) = block_on(subscription.next()).expect("next should succeed") {
            events.push(event);
        }

        events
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
        let mut subscription = log.subscribe();
        append(&log, "account.opened");
        remaining(&mut subscription);

        append(&log, "account.closed");
        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(next, Some(event("account.closed")));
    }

    #[test]
    fn next_after_caught_up_returns_none() {
        let log = Log::new(Store::new());
        let mut subscription = log.subscribe();
        append(&log, "account.opened");
        remaining(&mut subscription);

        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(next, None);
    }

    #[test]
    fn next_on_empty_log_returns_none() {
        let log = Log::new(Store::new());
        let mut subscription = log.subscribe();

        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(next, None);
    }

    #[test]
    fn next_on_second_subscription_returns_events_that_the_first_returned() {
        let log = Log::new(Store::new());
        append(&log, "account.opened");
        append(&log, "account.closed");
        let mut first = log.subscribe();
        let mut second = log.subscribe();
        remaining(&mut first);

        let events = remaining(&mut second);

        assert_eq!(events, [event("account.opened"), event("account.closed")]);
    }

    #[test]
    fn next_on_subscription_created_before_append_returns_the_event() {
        let log = Log::new(Store::new());
        let mut subscription = log.subscribe();

        append(&log, "account.opened");
        let next = block_on(subscription.next()).expect("next should succeed");

        assert_eq!(next, Some(event("account.opened")));
    }

    #[test]
    fn next_returns_each_event_once() {
        let log = Log::new(Store::new());
        let mut subscription = log.subscribe();
        append(&log, "account.opened");
        block_on(subscription.next()).expect("next should succeed");

        append(&log, "account.renamed");
        append(&log, "account.closed");
        let events = remaining(&mut subscription);

        assert_eq!(events, [event("account.renamed"), event("account.closed")]);
    }

    #[test]
    fn next_returns_events_in_the_order_of_recording() {
        let log = Log::new(Store::new());
        append(&log, "account.opened");
        append(&log, "account.renamed");
        append(&log, "account.closed");
        let mut subscription = log.subscribe();

        let events = remaining(&mut subscription);

        assert_eq!(
            events,
            [
                event("account.opened"),
                event("account.renamed"),
                event("account.closed"),
            ]
        );
    }
}
