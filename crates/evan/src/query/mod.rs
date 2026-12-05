//! The rule that selects events of a log

use std::collections::BTreeSet;

use bon::Builder;
use getset::Getters;

use crate::{Event, Kind, Tag};

/// A rule that selects events of a log by their kinds and their tags
///
/// An application gives a query to [`Log::select`] to read the events that
/// a decision depends on. The [`Selection`] that it gets holds these events
/// and keeps the query. [`Selection::append`] then records an event only if
/// the log recorded no newer event that the query selects.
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
/// A query selects an event that has **one of the kinds** and **each of the
/// tags** of the query. An event can have more tags than the query.
///
/// A query without kinds selects no event. A query without tags selects the
/// events of its kinds with any tags.
///
/// The kinds and the tags are sets. Thus their order has no meaning, and a
/// repeated kind or tag counts one time. Two queries are equal if they have
/// the same kinds and the same tags.
///
/// A query compares a kind or a tag as a full text, byte by byte. It does not
/// interpret a part of the text.
///
/// # Examples
///
/// ```
/// use evan::{Event, Kind, Query, Tag};
///
/// let query = Query::builder()
///     .kinds([Kind::new("account.opened"), Kind::new("account.closed")])
///     .tags([Tag::new("account:123")])
///     .build();
///
/// let event = Event::builder()
///     .kind("account.opened")
///     .tags([Tag::new("account:123"), Tag::new("user:ada")])
///     .payload(b"{}")
///     .build();
///
/// assert!(query.selects(&event));
/// ```
#[derive(Clone, Eq, PartialEq, Debug, Builder, Getters)]
pub struct Query {
    /// The kinds of the events that the query selects
    ///
    /// The kinds are a set, so the order of the kinds has no meaning, and a
    /// repeated kind counts one time.
    #[builder(with = FromIterator::from_iter)]
    #[getset(get = "pub")]
    kinds: BTreeSet<Kind>,

    /// The tags that an event must have, so that the query selects it
    ///
    /// The tags are a set, as the tags of an event are. Without tags, the
    /// query selects the events of its kinds with any tags.
    #[builder(default, with = FromIterator::from_iter)]
    #[getset(get = "pub")]
    tags: BTreeSet<Tag>,
}

impl Query {
    /// Returns `true` if the query selects an event
    ///
    /// The function reads only the kind and the tags of the event. A store
    /// can apply the same rule in a different way, such as in a statement of
    /// a database. Each store must select the same events as this function.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Event, Kind, Query};
    ///
    /// let query = Query::builder()
    ///     .kinds([Kind::new("account.opened")])
    ///     .build();
    ///
    /// let closed = Event::builder().kind("account.closed").payload(b"{}").build();
    ///
    /// assert!(!query.selects(&closed));
    /// ```
    pub fn selects(&self, event: &Event) -> bool {
        self.kinds.contains(event.kind()) && self.tags.is_subset(event.tags())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Query;
    use crate::{Event, Kind, Tag};

    fn query(kinds: &[&str], tags: &[&str]) -> Query {
        Query::builder()
            .kinds(kinds.iter().map(|kind| Kind::new(*kind)))
            .tags(tags.iter().map(|tag| Tag::new(*tag)))
            .build()
    }

    fn event(kind: &str, tags: &[&str]) -> Event {
        Event::builder()
            .kind(kind)
            .tags(tags.iter().map(|tag| Tag::new(*tag)))
            .payload(Vec::new())
            .build()
    }

    #[test]
    fn build_with_lists_in_a_different_order_gives_an_equal_query() {
        let first = query(
            &["account.opened", "account.closed"],
            &["account:123", "user:ada"],
        );

        let second = query(
            &["account.closed", "account.opened"],
            &["user:ada", "account:123"],
        );

        assert_eq!(first, second);
    }

    #[test]
    fn build_with_repeated_kind_keeps_the_kind_one_time() {
        let query = query(&["account.opened", "account.opened"], &[]);

        let kinds = query.kinds();

        assert_eq!(kinds.len(), 1);
    }

    #[test]
    fn build_without_tags_gives_a_query_without_tags() {
        let query = Query::builder()
            .kinds([Kind::new("account.opened")])
            .build();

        let tags = query.tags();

        assert!(tags.is_empty());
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
    fn selects_with_each_tag_and_more_tags_on_the_event_returns_true() {
        let query = query(&["account.opened"], &["account:123"]);
        let event = event("account.opened", &["account:123", "user:ada"]);

        let selected = query.selects(&event);

        assert!(selected);
    }

    #[test]
    fn selects_with_kind_in_the_query_and_no_tags_returns_true() {
        let query = query(&["account.opened", "account.closed"], &[]);
        let event = event("account.closed", &["account:123"]);

        let selected = query.selects(&event);

        assert!(selected);
    }

    #[test]
    fn selects_with_kind_that_differs_in_case_returns_false() {
        let query = query(&["account.opened"], &[]);
        let event = event("Account.Opened", &[]);

        let selected = query.selects(&event);

        assert!(!selected);
    }

    #[test]
    fn selects_with_kind_that_is_not_in_the_query_returns_false() {
        let query = query(&["account.opened"], &[]);
        let event = event("account.closed", &[]);

        let selected = query.selects(&event);

        assert!(!selected);
    }

    #[test]
    fn selects_with_only_a_part_of_the_tags_on_the_event_returns_false() {
        let query = query(&["account.opened"], &["account:123", "user:ada"]);
        let event = event("account.opened", &["account:123"]);

        let selected = query.selects(&event);

        assert!(!selected);
    }

    #[test]
    fn selects_without_kinds_returns_false() {
        let query = query(&[], &[]);
        let event = event("account.opened", &[]);

        let selected = query.selects(&event);

        assert!(!selected);
    }
}
