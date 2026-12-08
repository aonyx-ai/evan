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
    use std::time::SystemTime;

    use super::Guard;
    use crate::executor::block_on;
    use crate::memory::Store;
    use crate::{AppendOutcome, Event, Kind, Log, Query, QueryItem, RecordedEvent, Selection, Tag};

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
        Query::any_of([QueryItem::builder()
            .kinds([Kind::new("user.registered"), Kind::new("user.renamed")])
            .tags([Tag::new("username:ada")])
            .build()])
    }

    fn booked(tags: &[&str]) -> Event {
        tagged("seat.booked", tags)
    }

    fn released(tags: &[&str]) -> Event {
        tagged("seat.released", tags)
    }

    /// Returns a query with one item for each tag, which selects the events
    /// that book or release a seat with that tag
    fn booking_query(tags: &[&str]) -> Query {
        Query::any_of(tags.iter().map(|tag| {
            QueryItem::builder()
                .kinds([Kind::new("seat.booked"), Kind::new("seat.released")])
                .tags([Tag::new(*tag)])
                .build()
        }))
    }

    fn kinds(events: &[RecordedEvent]) -> Vec<&str> {
        events
            .iter()
            .map(|recorded| recorded.event().kind().get())
            .collect()
    }

    fn append(log: &Log, event: Event) {
        block_on(log.append(event)).expect("append should succeed");
    }

    fn select(log: &Log) -> Selection {
        block_on(log.select(&query())).expect("select should succeed")
    }

    fn select_for_booking(log: &Log, tags: &[&str]) -> Selection {
        block_on(log.select(&booking_query(tags))).expect("select should succeed")
    }

    fn append_through(selection: &Selection, event: Event) -> AppendOutcome {
        block_on(selection.append(event)).expect("append should succeed")
    }

    /// Returns the number of bookings that no later release ended
    fn open_bookings(events: &[RecordedEvent]) -> usize {
        events.iter().fold(0, |open: usize, recorded| {
            if recorded.event().kind().get() == "seat.booked" {
                open + 1
            } else {
                open.saturating_sub(1)
            }
        })
    }

    /// Books a seat for a passenger if the selected events show that the seat
    /// is free and that the passenger has no seat
    ///
    /// The function returns `None` if the decision refuses the booking.
    fn book_if_free(log: &Log, tags: &[&str]) -> Option<AppendOutcome> {
        let selection = select_for_booking(log, tags);
        if open_bookings(selection.events()) > 0 {
            return None;
        }

        Some(append_through(&selection, booked(tags)))
    }

    fn recorded_kinds(log: &Log) -> Vec<String> {
        let mut subscription = log.subscribe("reader");
        let mut kinds = Vec::new();

        while let Some(recorded) = block_on(subscription.next()).expect("next should succeed") {
            kinds.push(recorded.event().kind().get().to_owned());
        }

        kinds
    }

    fn outcomes_of_appends_at_the_same_time(
        appends: Vec<(Selection, Event)>,
    ) -> Vec<AppendOutcome> {
        let start = Barrier::new(appends.len());
        let start = &start;

        thread::scope(|scope| {
            let threads: Vec<_> = appends
                .into_iter()
                .map(|(selection, event)| {
                    scope.spawn(move || {
                        start.wait();

                        append_through(&selection, event)
                    })
                })
                .collect();

            threads
                .into_iter()
                .map(|thread| thread.join().expect("the thread should not panic"))
                .collect()
        })
    }

    fn recorded(outcomes: &[AppendOutcome]) -> usize {
        outcomes
            .iter()
            .filter(|outcome| **outcome == AppendOutcome::Recorded)
            .count()
    }

    #[test]
    fn append_after_a_booking_for_the_same_passenger_returns_selection_outdated() {
        let log = Log::new(Store::new());
        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]);
        append(&log, booked(&["seat:14C", "passenger:ada"]));

        let outcome = append_through(&selection, booked(&["seat:12A", "passenger:ada"]));

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[test]
    fn append_after_a_booking_of_a_different_seat_for_a_different_passenger_returns_recorded() {
        let log = Log::new(Store::new());
        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]);
        append(&log, booked(&["seat:14C", "passenger:grace"]));

        let outcome = append_through(&selection, booked(&["seat:12A", "passenger:ada"]));

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[test]
    fn append_after_a_booking_of_the_same_seat_returns_selection_outdated() {
        let log = Log::new(Store::new());
        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]);
        append(&log, booked(&["seat:12A", "passenger:grace"]));

        let outcome = append_through(&selection, booked(&["seat:12A", "passenger:ada"]));

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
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
        let appends = (0..THREADS).map(|_| (select(&log), registered())).collect();

        let outcomes = outcomes_of_appends_at_the_same_time(appends);

        assert_eq!(recorded(&outcomes), 1);
    }

    #[test]
    fn append_from_several_threads_for_the_same_passenger_records_one_booking() {
        let log = Log::new(Store::new());
        let appends = (0..THREADS)
            .map(|seat| {
                let seat = format!("seat:{seat}A");
                let tags = [seat.as_str(), "passenger:ada"];

                (select_for_booking(&log, &tags), booked(&tags))
            })
            .collect();

        let outcomes = outcomes_of_appends_at_the_same_time(appends);

        assert_eq!(recorded(&outcomes), 1);
    }

    #[test]
    fn append_from_several_threads_for_the_same_seat_records_one_booking() {
        let log = Log::new(Store::new());
        let appends = (0..THREADS)
            .map(|passenger| {
                let passenger = format!("passenger:{passenger}");
                let tags = ["seat:12A", passenger.as_str()];

                (select_for_booking(&log, &tags), booked(&tags))
            })
            .collect();

        let outcomes = outcomes_of_appends_at_the_same_time(appends);

        assert_eq!(recorded(&outcomes), 1);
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
    #[expect(
        deprecated,
        reason = "The test reads the time, and the type of the time is not stable yet."
    )]
    fn append_gives_the_event_the_time_of_the_append() {
        let log = Log::new(Store::new());
        let selection = select(&log);
        let event = registered();
        let id = event.id();
        let before = SystemTime::now();

        let _ = append_through(&selection, event);
        let after = SystemTime::now();
        let recorded_at = block_on(log.find(id))
            .expect("find should succeed")
            .and_then(|event| event.recorded_at());

        assert!(recorded_at.is_some_and(|time| (before..=after).contains(&time)));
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
    fn book_if_free_after_the_release_of_the_seat_returns_recorded() {
        let log = Log::new(Store::new());
        append(&log, booked(&["seat:12A", "passenger:ada"]));
        append(&log, released(&["seat:12A", "passenger:ada"]));

        let outcome = book_if_free(&log, &["seat:12A", "passenger:grace"]);

        assert_eq!(outcome, Some(AppendOutcome::Recorded));
    }

    #[test]
    fn book_if_free_for_a_passenger_with_a_seat_returns_none() {
        let log = Log::new(Store::new());
        append(&log, booked(&["seat:14C", "passenger:grace"]));

        let outcome = book_if_free(&log, &["seat:12A", "passenger:grace"]);

        assert_eq!(outcome, None);
    }

    #[test]
    fn book_if_free_with_an_occupied_seat_returns_none() {
        let log = Log::new(Store::new());
        append(&log, booked(&["seat:12A", "passenger:ada"]));

        let outcome = book_if_free(&log, &["seat:12A", "passenger:grace"]);

        assert_eq!(outcome, None);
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

    #[test]
    fn select_with_an_event_that_two_items_select_returns_the_event_one_time() {
        let log = Log::new(Store::new());
        append(&log, booked(&["seat:12A", "passenger:ada"]));

        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]);

        assert_eq!(selection.events().len(), 1);
    }

    #[test]
    fn select_with_two_items_returns_the_events_of_each_item_in_the_order_of_recording() {
        let log = Log::new(Store::new());
        let of_the_seat = booked(&["seat:12A", "passenger:grace"]);
        let of_the_passenger = booked(&["seat:14C", "passenger:ada"]);
        append(&log, of_the_seat.clone());
        append(&log, booked(&["seat:20F", "passenger:edsger"]));
        append(&log, of_the_passenger.clone());

        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]);
        let events: Vec<&Event> = selection
            .events()
            .iter()
            .map(RecordedEvent::event)
            .collect();

        assert_eq!(events, [&of_the_seat, &of_the_passenger]);
    }
}
