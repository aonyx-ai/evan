//! A reader that pulls the events of a log in memory

use super::Log;
use crate::Event;

/// A reader that returns the events of a [`Log`] in the order of recording
///
/// [`Log::subscribe`] creates a subscription at the beginning of the log.
/// Each call to [`next`] returns the next event, until the subscription has
/// returned all events of the log. The subscription keeps its place in the log
/// privately, and it returns each event one time. Each subscription has its
/// own place, so two subscriptions do not change each other.
///
/// A subscription keeps the log alive. It sees each event that any handle of
/// the log appends, also after the subscription was created.
///
/// [`next`]: Subscription::next
///
/// # Examples
///
/// ```
/// use evan::Event;
/// use evan::memory::Log;
///
/// # async fn example() {
/// let log = Log::new();
/// log.append(Event::builder().kind("account.opened").payload(b"{}").build())
///     .await;
/// log.append(Event::builder().kind("account.closed").payload(b"{}").build())
///     .await;
///
/// let mut subscription = log.subscribe();
/// let mut kinds = Vec::new();
/// while let Some(event) = subscription.next().await {
///     kinds.push(event.kind().get().to_owned());
/// }
///
/// assert_eq!(kinds, ["account.opened", "account.closed"]);
/// # }
/// ```
#[derive(Debug)]
pub struct Subscription {
    /// The log that the subscription reads
    log: Log,

    /// The index of the event that the next call to `next` returns
    next_index: usize,
}

impl Subscription {
    /// Creates a subscription at the beginning of a log
    pub(super) fn new(log: Log) -> Self {
        Self { log, next_index: 0 }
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
    /// returns `None` immediately. To read events that come later, call the
    /// function again later.
    ///
    /// The function returns a copy of the event, so the log keeps the event
    /// for the other subscriptions.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Event;
    /// use evan::memory::Log;
    ///
    /// # async fn example() {
    /// let log = Log::new();
    /// let mut subscription = log.subscribe();
    ///
    /// assert_eq!(subscription.next().await, None);
    ///
    /// let event = Event::builder().kind("account.opened").payload(b"{}").build();
    /// log.append(event.clone()).await;
    ///
    /// assert_eq!(subscription.next().await, Some(event));
    /// # }
    /// ```
    pub async fn next(&mut self) -> Option<Event> {
        let event = self.log.event_at(self.next_index)?;
        self.next_index += 1;

        Some(event)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Subscription;
    use crate::Event;
    use crate::memory::Log;
    use crate::memory::executor::block_on;

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn append(log: &Log, kind: &str) {
        block_on(log.append(event(kind)));
    }

    fn remaining(subscription: &mut Subscription) -> Vec<Event> {
        let mut events = Vec::new();

        while let Some(event) = block_on(subscription.next()) {
            events.push(event);
        }

        events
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
    fn next_after_caught_up_and_append_returns_the_new_event() {
        let log = Log::new();
        let mut subscription = log.subscribe();
        append(&log, "account.opened");
        remaining(&mut subscription);

        append(&log, "account.closed");
        let next = block_on(subscription.next());

        assert_eq!(next, Some(event("account.closed")));
    }

    #[test]
    fn next_after_caught_up_returns_none() {
        let log = Log::new();
        let mut subscription = log.subscribe();
        append(&log, "account.opened");
        remaining(&mut subscription);

        let next = block_on(subscription.next());

        assert_eq!(next, None);
    }

    #[test]
    fn next_on_empty_log_returns_none() {
        let log = Log::new();
        let mut subscription = log.subscribe();

        let next = block_on(subscription.next());

        assert_eq!(next, None);
    }

    #[test]
    fn next_on_second_subscription_returns_events_that_the_first_returned() {
        let log = Log::new();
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
        let log = Log::new();
        let mut subscription = log.subscribe();

        append(&log, "account.opened");
        let next = block_on(subscription.next());

        assert_eq!(next, Some(event("account.opened")));
    }

    #[test]
    fn next_returns_each_event_once() {
        let log = Log::new();
        let mut subscription = log.subscribe();
        append(&log, "account.opened");
        block_on(subscription.next());

        append(&log, "account.renamed");
        append(&log, "account.closed");
        let events = remaining(&mut subscription);

        assert_eq!(events, [event("account.renamed"), event("account.closed")]);
    }

    #[test]
    fn next_returns_events_in_the_order_of_recording() {
        let log = Log::new();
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
