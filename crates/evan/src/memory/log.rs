//! The handle of an event log in memory

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::Subscription;
use crate::Event;

/// An event log that keeps its events in the memory of the process
///
/// The log records each event at the end of the log. The order of the log is
/// the order of recording. Evan does not sort the events again, and it makes
/// no claim about the time at which an event occurred. If two tasks append at
/// the same time, the log records one event first, and each subscription
/// returns the two events in that same order.
///
/// A `Log` is a handle. A clone is cheap, and each clone refers to the same
/// events. Thus you can give a clone to each task or thread that appends or
/// reads. A mutex inside the log puts the appends in one order. No function
/// keeps the mutex locked across an `.await`.
///
/// The log keeps every event until the last handle and the last
/// [`Subscription`] are dropped. It has no limit on the number of events. If
/// a thread panics while it appends or reads, the log stays usable for the
/// other threads, and it keeps all recorded events.
///
/// # Examples
///
/// ```
/// use evan::Event;
/// use evan::memory::Log;
///
/// # async fn example() {
/// let log = Log::new();
/// let writer = log.clone();
///
/// writer
///     .append(Event::builder().kind("account.opened").payload(b"{}").build())
///     .await;
///
/// let mut subscription = log.subscribe();
///
/// assert!(subscription.next().await.is_some());
/// # }
/// ```
#[derive(Clone, Debug, Default)]
pub struct Log {
    /// The recorded events, in the order of recording
    events: Arc<Mutex<Vec<Event>>>,
}

impl Log {
    /// Creates an empty log
    ///
    /// Each call creates a different log. To share a log, clone the handle.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::memory::Log;
    ///
    /// # async fn example() {
    /// let log = Log::new();
    ///
    /// assert!(log.subscribe().next().await.is_none());
    /// # }
    /// ```
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an event at the end of the log
    ///
    /// After this function returns, each subscription of the log can return
    /// the event. This includes a subscription that existed before the call.
    /// The function locks the log for a short time and does not wait for
    /// anything else.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Event;
    /// use evan::memory::Log;
    ///
    /// # async fn example() {
    /// let log = Log::new();
    /// let event = Event::builder().kind("account.opened").payload(b"{}").build();
    ///
    /// log.append(event.clone()).await;
    ///
    /// assert_eq!(log.subscribe().next().await, Some(event));
    /// # }
    /// ```
    pub async fn append(&self, event: Event) {
        self.lock().push(event);
    }

    /// Returns a subscription that starts at the beginning of the log
    ///
    /// The subscription returns every event of the log, also the events that
    /// were recorded before this call. Each subscription keeps its own place in
    /// the log, so two subscriptions do not change each other.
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
    ///
    /// let mut subscription = log.subscribe();
    ///
    /// assert!(subscription.next().await.is_some());
    /// # }
    /// ```
    pub fn subscribe(&self) -> Subscription {
        Subscription::new(self.clone())
    }

    /// Returns a copy of the event at an index of the log, if it exists
    pub(super) fn event_at(&self, index: usize) -> Option<Event> {
        self.lock().get(index).cloned()
    }

    /// Locks the events of the log
    ///
    /// If a thread panicked while it held the lock, the mutex is poisoned.
    /// This function then takes the lock all the same, because the events are
    /// still valid. A thread holds the lock only to push one event or to clone
    /// one event. A clone does not change the vector. `Vec::push` reserves
    /// space before it writes the event. Thus a panic in a push leaves the
    /// vector as it was before the push.
    fn lock(&self) -> MutexGuard<'_, Vec<Event>> {
        self.events.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use super::Log;
    use crate::Event;
    use crate::memory::Subscription;
    use crate::memory::executor::block_on;

    /// The number of threads that append at the same time
    const THREADS: usize = 8;

    /// The number of events that each thread appends
    const EVENTS_PER_THREAD: usize = 100;

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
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
                        block_on(log.append(event(&kind)));
                    }
                });
            }
        });
    }

    fn remaining_kinds(subscription: &mut Subscription) -> Vec<String> {
        let mut kinds = Vec::new();

        while let Some(event) = block_on(subscription.next()) {
            kinds.push(event.kind().get().to_owned());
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
        let log = Log::new();
        let mut first = log.subscribe();
        let mut second = log.subscribe();

        append_from_several_threads(&log);
        let first = remaining_kinds(&mut first);
        let second = remaining_kinds(&mut second);

        assert_eq!(first, second);
    }

    #[test]
    fn append_from_several_threads_keeps_the_order_of_each_thread() {
        let log = Log::new();

        append_from_several_threads(&log);
        let kinds = remaining_kinds(&mut log.subscribe());
        let kinds: Vec<Vec<String>> = (0..THREADS)
            .map(|thread| kinds_of_thread(&kinds, thread))
            .collect();

        assert_eq!(kinds, kinds_by_thread());
    }

    #[test]
    fn append_from_several_threads_records_every_event() {
        let log = Log::new();
        let mut expected = kinds_by_thread().concat();
        expected.sort();

        append_from_several_threads(&log);
        let mut kinds = remaining_kinds(&mut log.subscribe());
        kinds.sort();

        assert_eq!(kinds, expected);
    }

    #[test]
    fn append_while_a_subscription_reads_gives_it_the_order_of_a_later_subscription() {
        let log = Log::new();
        let mut reader = log.subscribe();
        let appending = AtomicBool::new(true);

        let during = thread::scope(|scope| {
            let reader = scope.spawn(|| kinds_while_appending(&mut reader, &appending));
            append_from_several_threads(&log);
            appending.store(false, Ordering::Release);

            reader.join()
        })
        .expect("the thread that reads should not panic");
        let after = remaining_kinds(&mut log.subscribe());

        assert_eq!(during, after);
    }

    #[test]
    fn clone_refers_to_the_same_events() {
        let log = Log::new();
        let clone = log.clone();

        block_on(clone.append(event("account.opened")));
        let first = block_on(log.subscribe().next());

        assert_eq!(first, Some(event("account.opened")));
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
    fn new_returns_a_different_log_for_each_call() {
        let first = Log::new();
        let second = Log::new();

        block_on(first.append(event("account.opened")));
        let next = block_on(second.subscribe().next());

        assert_eq!(next, None);
    }
}
