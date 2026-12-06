//! One rule of a query

use std::collections::BTreeSet;

use bon::Builder;
use getset::Getters;

use crate::{Event, Kind, Tag};

/// One rule of a [`Query`], which selects events by their kinds and their
/// tags
///
/// A decision depends on one rule or on more than one. For example, a
/// booking depends on the events of a seat and on the events of a
/// passenger. An application builds one item for each rule, and gives the
/// items to [`Query::any_of`].
///
/// The item holds no events and no place in a log. Thus a clone is cheap,
/// and an application can use one item in many queries.
///
/// [`Query`]: crate::Query
/// [`Query::any_of`]: crate::Query::any_of
///
/// # Selection
///
/// An item selects an event that has **one of the kinds** and **each of the
/// tags** of the item. An event can have more tags than the item.
///
/// An item without kinds selects no event. An item without tags selects the
/// events of its kinds with any tags.
///
/// The kinds and the tags are sets. Thus their order has no meaning, and a
/// repeated kind or tag counts one time. Two items are equal if they have
/// the same kinds and the same tags.
///
/// An item compares a kind or a tag as a full text, byte by byte. It does not
/// interpret a part of the text.
///
/// # Examples
///
/// ```
/// use evan::{Event, Kind, QueryItem, Tag};
///
/// let item = QueryItem::builder()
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
/// assert!(item.selects(&event));
/// ```
#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Debug, Builder, Getters)]
pub struct QueryItem {
    /// The kinds of the events that the item selects
    ///
    /// The kinds are a set, so the order of the kinds has no meaning, and a
    /// repeated kind counts one time.
    #[builder(with = FromIterator::from_iter)]
    #[getset(get = "pub")]
    kinds: BTreeSet<Kind>,

    /// The tags that an event must have, so that the item selects it
    ///
    /// The tags are a set, as the tags of an event are. Without tags, the
    /// item selects the events of its kinds with any tags.
    #[builder(default, with = FromIterator::from_iter)]
    #[getset(get = "pub")]
    tags: BTreeSet<Tag>,
}

impl QueryItem {
    /// Returns `true` if the item selects an event
    ///
    /// The function reads only the kind and the tags of the event.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Event, Kind, QueryItem};
    ///
    /// let item = QueryItem::builder()
    ///     .kinds([Kind::new("account.opened")])
    ///     .build();
    ///
    /// let closed = Event::builder().kind("account.closed").payload(b"{}").build();
    ///
    /// assert!(!item.selects(&closed));
    /// ```
    pub fn selects(&self, event: &Event) -> bool {
        self.kinds.contains(event.kind()) && self.tags.is_subset(event.tags())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::QueryItem;
    use crate::{Event, Kind, Tag};

    fn item(kinds: &[&str], tags: &[&str]) -> QueryItem {
        QueryItem::builder()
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
    fn build_with_lists_in_a_different_order_gives_an_equal_item() {
        let first = item(
            &["account.opened", "account.closed"],
            &["account:123", "user:ada"],
        );

        let second = item(
            &["account.closed", "account.opened"],
            &["user:ada", "account:123"],
        );

        assert_eq!(first, second);
    }

    #[test]
    fn build_with_repeated_kind_keeps_the_kind_one_time() {
        let item = item(&["account.opened", "account.opened"], &[]);

        let kinds = item.kinds();

        assert_eq!(kinds.len(), 1);
    }

    #[test]
    fn build_without_tags_gives_an_item_without_tags() {
        let item = QueryItem::builder()
            .kinds([Kind::new("account.opened")])
            .build();

        let tags = item.tags();

        assert!(tags.is_empty());
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<QueryItem>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<QueryItem>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<QueryItem>();
    }

    #[test]
    fn selects_with_each_tag_and_more_tags_on_the_event_returns_true() {
        let item = item(&["account.opened"], &["account:123"]);
        let event = event("account.opened", &["account:123", "user:ada"]);

        let selected = item.selects(&event);

        assert!(selected);
    }

    #[test]
    fn selects_with_kind_in_the_item_and_no_tags_returns_true() {
        let item = item(&["account.opened", "account.closed"], &[]);
        let event = event("account.closed", &["account:123"]);

        let selected = item.selects(&event);

        assert!(selected);
    }

    #[test]
    fn selects_with_kind_that_differs_in_case_returns_false() {
        let item = item(&["account.opened"], &[]);
        let event = event("Account.Opened", &[]);

        let selected = item.selects(&event);

        assert!(!selected);
    }

    #[test]
    fn selects_with_kind_that_is_not_in_the_item_returns_false() {
        let item = item(&["account.opened"], &[]);
        let event = event("account.closed", &[]);

        let selected = item.selects(&event);

        assert!(!selected);
    }

    #[test]
    fn selects_with_only_a_part_of_the_tags_on_the_event_returns_false() {
        let item = item(&["account.opened"], &["account:123", "user:ada"]);
        let event = event("account.opened", &["account:123"]);

        let selected = item.selects(&event);

        assert!(!selected);
    }

    #[test]
    fn selects_without_kinds_returns_false() {
        let item = item(&[], &[]);
        let event = event("account.opened", &[]);

        let selected = item.selects(&event);

        assert!(!selected);
    }
}
