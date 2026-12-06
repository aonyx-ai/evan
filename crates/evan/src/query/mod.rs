//! The rules that select events of a log

mod query_item;

use std::collections::BTreeSet;

use getset::Getters;

pub use self::query_item::QueryItem;
use crate::Event;

/// The rules that select the events that a decision depends on
///
/// A query holds a set of items, and each [`QueryItem`] is one rule. An
/// application gives a query to [`Log::select`] to read the events that a
/// decision depends on. The [`Selection`] that it gets holds these events
/// and keeps the query. [`Selection::append`] then records an event only if
/// the log recorded no newer event that the query selects.
///
/// Some decisions depend on more than one rule. For example, a booking of a
/// seat needs a seat that is free and a passenger who has no seat. A query
/// with one item for the seat and one item for the passenger guards the two
/// rules with one append.
///
/// The query holds no events and no place in a log. Thus a clone is cheap,
/// and an application can use one query for many reads.
///
/// [`Log::select`]: crate::Log::select
/// [`Selection`]: crate::Selection
/// [`Selection::append`]: crate::Selection::append
///
/// # Selection
///
/// A query selects an event that **one of its items** selects. The
/// documentation of [`QueryItem`] gives the rule of an item. A read with the
/// query returns an event one time, also when more than one item selects it.
///
/// A query without items selects no event.
///
/// The items are a set. Thus their order has no meaning, and a repeated item
/// counts one time. Two queries are equal if they have the same items.
///
/// # Examples
///
/// The query selects each event that books or releases the seat `12A`, and
/// each event that books or releases a seat for the passenger Ada.
///
/// ```
/// use evan::{Event, Kind, Query, QueryItem, Tag};
///
/// let kinds = [Kind::new("seat.booked"), Kind::new("seat.released")];
/// let seat = QueryItem::builder()
///     .kinds(kinds.clone())
///     .tags([Tag::new("seat:12A")])
///     .build();
/// let passenger = QueryItem::builder()
///     .kinds(kinds)
///     .tags([Tag::new("passenger:ada")])
///     .build();
/// let query = Query::any_of([seat, passenger]);
///
/// let booked = Event::builder()
///     .kind("seat.booked")
///     .tags([Tag::new("seat:14C"), Tag::new("passenger:ada")])
///     .payload(b"{}")
///     .build();
///
/// assert!(query.selects(&booked));
/// ```
#[derive(Clone, Eq, PartialEq, Debug, Getters)]
pub struct Query {
    /// The items of the query, each of which is one rule
    ///
    /// The items are a set, so the order of the items has no meaning, and a
    /// repeated item counts one time.
    #[getset(get = "pub")]
    items: BTreeSet<QueryItem>,
}

impl Query {
    /// Creates a query that selects an event that one of the items selects
    ///
    /// Give one item for each rule that the decision depends on. A query
    /// with one item is the usual query for one rule.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Kind, Query, QueryItem};
    ///
    /// let opened = QueryItem::builder()
    ///     .kinds([Kind::new("account.opened")])
    ///     .build();
    ///
    /// let query = Query::any_of([opened]);
    ///
    /// assert_eq!(query.items().len(), 1);
    /// ```
    pub fn any_of(items: impl IntoIterator<Item = QueryItem>) -> Self {
        Self {
            items: items.into_iter().collect(),
        }
    }

    /// Returns `true` if the query selects an event
    ///
    /// The function reads only the kind and the tags of the event. A store
    /// can apply the same rule in a different way, such as in a statement of
    /// a database. Each store must select the same events as this function.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Event, Kind, Query, QueryItem};
    ///
    /// let opened = QueryItem::builder()
    ///     .kinds([Kind::new("account.opened")])
    ///     .build();
    /// let query = Query::any_of([opened]);
    ///
    /// let closed = Event::builder().kind("account.closed").payload(b"{}").build();
    ///
    /// assert!(!query.selects(&closed));
    /// ```
    pub fn selects(&self, event: &Event) -> bool {
        self.items.iter().any(|item| item.selects(event))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::{Query, QueryItem};
    use crate::{Event, Kind, Tag};

    fn item(tag: &str) -> QueryItem {
        QueryItem::builder()
            .kinds([Kind::new("seat.booked"), Kind::new("seat.released")])
            .tags([Tag::new(tag)])
            .build()
    }

    fn booked(tags: &[&str]) -> Event {
        Event::builder()
            .kind("seat.booked")
            .tags(tags.iter().map(|tag| Tag::new(*tag)))
            .payload(Vec::new())
            .build()
    }

    #[test]
    fn any_of_with_items_in_a_different_order_gives_an_equal_query() {
        let first = Query::any_of([item("seat:12A"), item("passenger:ada")]);

        let second = Query::any_of([item("passenger:ada"), item("seat:12A")]);

        assert_eq!(first, second);
    }

    #[test]
    fn any_of_with_repeated_item_keeps_the_item_one_time() {
        let query = Query::any_of([item("seat:12A"), item("seat:12A")]);

        let items = query.items();

        assert_eq!(items.len(), 1);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Query>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Query>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Query>();
    }

    #[test]
    fn selects_with_event_that_no_item_selects_returns_false() {
        let query = Query::any_of([item("seat:12A"), item("passenger:ada")]);
        let event = booked(&["seat:14C", "passenger:grace"]);

        let selected = query.selects(&event);

        assert!(!selected);
    }

    #[test]
    fn selects_with_event_that_only_the_first_item_selects_returns_true() {
        let query = Query::any_of([item("passenger:ada"), item("seat:12A")]);
        let event = booked(&["seat:14C", "passenger:ada"]);

        let selected = query.selects(&event);

        assert!(selected);
    }

    #[test]
    fn selects_with_event_that_only_the_last_item_selects_returns_true() {
        let query = Query::any_of([item("passenger:ada"), item("seat:12A")]);
        let event = booked(&["seat:12A", "passenger:grace"]);

        let selected = query.selects(&event);

        assert!(selected);
    }

    #[test]
    fn selects_without_items_returns_false() {
        let query = Query::any_of([]);
        let event = booked(&["seat:12A"]);

        let selected = query.selects(&event);

        assert!(!selected);
    }
}
