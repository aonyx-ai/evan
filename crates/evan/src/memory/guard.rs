//! The guard that records an event in a store in memory

use async_trait::async_trait;
use bon::Builder;

use super::Store;
use crate::{AppendEventError, AppendOutcome, Event, Query};

/// The guard of a [`Store`], which records an event only if its selection is
/// still complete
///
/// A guard keeps the store alive. It holds the query of its selection and
/// the index where the read of the selection ended.
#[derive(Debug, Builder)]
pub(super) struct Guard {
    /// The store that the guard appends to
    store: Store,

    /// The query that selected the events of the selection
    query: Query,

    /// The index of the first event that the read of the selection did not
    /// see
    ///
    /// An event that the store records after the read has this index or a
    /// higher one.
    next_index: usize,
}

#[async_trait]
impl crate::Guard for Guard {
    /// Records an event at the end of the store if the selection is still
    /// complete
    ///
    /// The function locks the store for a short time and does not wait for
    /// anything else. It always returns `Ok`.
    async fn append(&self, event: Event) -> Result<AppendOutcome, AppendEventError> {
        Ok(self
            .store
            .append_unless_selected(event, &self.query, self.next_index))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::sync::Barrier;
    use std::thread;

    use super::Guard;
    use crate::executor::block_on;
    use crate::memory::Store;
    use crate::{AppendOutcome, Event, Kind, Log, Query, Selection, Tag};

    /// The number of threads that append through a selection at the same time
    const THREADS: usize = 8;

    fn tagged(kind: &str, tags: &[&str]) -> Event {
        Event::builder()
            .kind(kind)
            .tags(tags.iter().map(|tag| Tag::new(*tag)))
            .payload(Vec::new())
            .build()
    }

    fn registered() -> Event {
        tagged("user.registered", &["username:ada"])
    }

    fn query() -> Query {
        Query::builder()
            .kinds([Kind::new("user.registered"), Kind::new("user.renamed")])
            .tags([Tag::new("username:ada")])
            .build()
    }

    fn kinds(events: &[Event]) -> Vec<&str> {
        events.iter().map(|event| event.kind().get()).collect()
    }

    fn append(log: &Log, event: Event) {
        block_on(log.append(event)).expect("append should succeed");
    }

    fn select(log: &Log) -> Selection {
        block_on(log.select(&query())).expect("select should succeed")
    }

    fn append_through(selection: &Selection, event: Event) -> AppendOutcome {
        block_on(selection.append(event)).expect("append should succeed")
    }

    fn recorded_kinds(log: &Log) -> Vec<String> {
        let mut subscription = log.subscribe("reader");
        let mut kinds = Vec::new();

        while let Some(event) = block_on(subscription.next()).expect("next should succeed") {
            kinds.push(event.kind().get().to_owned());
        }

        kinds
    }

    fn outcomes_of_appends_at_the_same_time(log: &Log) -> Vec<AppendOutcome> {
        let start = Barrier::new(THREADS);
        let start = &start;

        thread::scope(|scope| {
            let threads: Vec<_> = (0..THREADS)
                .map(|_| {
                    let selection = select(log);

                    scope.spawn(move || {
                        start.wait();

                        append_through(&selection, registered())
                    })
                })
                .collect();

            threads
                .into_iter()
                .map(|thread| thread.join().expect("the thread should not panic"))
                .collect()
        })
    }

    #[test]
    fn append_after_a_selected_event_records_nothing() {
        let log = Log::new(Store::new());
        let selection = select(&log);
        append(&log, registered());

        let _ = append_through(&selection, tagged("user.renamed", &["username:ada"]));
        let kinds = recorded_kinds(&log);

        assert_eq!(kinds, ["user.registered"]);
    }

    #[test]
    fn append_after_a_selected_event_returns_selection_outdated() {
        let log = Log::new(Store::new());
        let selection = select(&log);
        append(&log, registered());

        let outcome = append_through(&selection, registered());

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[test]
    fn append_after_an_event_of_a_different_kind_returns_recorded() {
        let log = Log::new(Store::new());
        let selection = select(&log);
        append(&log, tagged("user.deleted", &["username:ada"]));

        let outcome = append_through(&selection, registered());

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[test]
    fn append_after_an_event_with_a_different_tag_returns_recorded() {
        let log = Log::new(Store::new());
        let selection = select(&log);
        append(&log, tagged("user.registered", &["username:grace"]));

        let outcome = append_through(&selection, registered());

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[test]
    fn append_from_several_threads_at_the_same_time_records_one_event() {
        let log = Log::new(Store::new());

        let outcomes = outcomes_of_appends_at_the_same_time(&log);
        let recorded = outcomes
            .iter()
            .filter(|outcome| **outcome == AppendOutcome::Recorded)
            .count();

        assert_eq!(recorded, 1);
    }

    #[test]
    fn append_from_two_selections_of_events_that_the_query_does_not_select_records_both() {
        let log = Log::new(Store::new());
        let first = select(&log);
        let second = select(&log);

        let outcomes = [
            append_through(&first, tagged("user.deleted", &["username:ada"])),
            append_through(&second, tagged("user.deleted", &["username:ada"])),
        ];

        assert_eq!(outcomes, [AppendOutcome::Recorded; 2]);
    }

    #[test]
    fn append_of_a_second_event_after_its_own_selected_event_returns_selection_outdated() {
        let log = Log::new(Store::new());
        let selection = select(&log);
        let _ = append_through(&selection, registered());

        let outcome = append_through(&selection, registered());

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[test]
    fn append_of_recorded_event_after_a_selected_event_returns_recorded() {
        let log = Log::new(Store::new());
        let selection = select(&log);
        let event = registered();
        let _ = append_through(&selection, event.clone());
        append(&log, tagged("user.renamed", &["username:ada"]));

        let outcome = append_through(&selection, event);

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[test]
    fn append_of_recorded_event_records_nothing() {
        let log = Log::new(Store::new());
        let selection = select(&log);
        let event = registered();
        let _ = append_through(&selection, event.clone());

        let _ = append_through(&selection, event);
        let kinds = recorded_kinds(&log);

        assert_eq!(kinds, ["user.registered"]);
    }

    #[test]
    fn append_records_the_event_at_the_end_of_the_store() {
        let log = Log::new(Store::new());
        append(&log, tagged("account.opened", &[]));
        let selection = select(&log);

        let _ = append_through(&selection, registered());
        let kinds = recorded_kinds(&log);

        assert_eq!(kinds, ["account.opened", "user.registered"]);
    }

    #[test]
    fn append_with_selected_events_before_the_selection_returns_recorded() {
        let log = Log::new(Store::new());
        append(&log, registered());
        let selection = select(&log);

        let outcome = append_through(&selection, tagged("user.renamed", &["username:ada"]));

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Guard>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Guard>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Guard>();
    }

    #[test]
    fn select_returns_the_selected_events_in_the_order_of_recording() {
        let log = Log::new(Store::new());
        append(&log, registered());
        append(&log, tagged("user.registered", &["username:grace"]));
        append(&log, tagged("user.renamed", &["username:ada", "user:1"]));
        append(&log, tagged("user.deleted", &["username:ada"]));

        let selection = select(&log);

        assert_eq!(
            kinds(selection.events()),
            ["user.registered", "user.renamed"]
        );
    }

    #[test]
    fn select_with_an_empty_store_returns_no_events() {
        let log = Log::new(Store::new());

        let selection = select(&log);

        assert!(selection.events().is_empty());
    }
}
