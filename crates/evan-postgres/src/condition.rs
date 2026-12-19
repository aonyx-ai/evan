//! The condition of a statement that tells if a query selects an event
//!
//! Three statements of the crate select events with a query. They are the
//! read of a selection, the insert of its guard, and the read of a
//! transactional subscription. A query holds a set of items, so the text of
//! the condition depends on the number of its items. This module writes
//! that text in one place. Thus each statement selects the same events.
//!
//! The read of a transactional subscription needs only the first event that
//! the query selects after a position. Thus it has a condition of its own.
//! If no item of the query has tags, PostgreSQL does not read the log to its
//! end with this condition. An item with tags keeps the comparison of the
//! other statements.

use evan::{Kind, Query, QueryItem, Tag};
use sqlx::{Postgres, QueryBuilder};

/// Adds the condition that a query selects a row of the table of events
///
/// The condition reads the columns `kind` and `tags`, so the statement must
/// read them from `evan_events`. It starts with `FALSE`. For each item of
/// the query, it adds `OR` and a comparison with the kinds and the tags of
/// the item. Thus a query without items selects no row. PostgreSQL removes
/// the constant before it plans the statement, so each comparison can use
/// an index of the table.
///
/// The function binds the kinds and the tags as parameters of the statement.
/// It writes no text of the query into the statement.
pub(crate) fn push_selected(statement: &mut QueryBuilder<Postgres>, query: &Query) {
    statement.push("(FALSE");
    for item in query.items() {
        statement.push(" OR ");
        push_selected_by_item(statement, item);
    }
    statement.push(")");
}

/// Adds a condition that is true for the first row after a position that a
/// query selects
///
/// The statement that uses the condition must read the rows of `evan_events`
/// after the position, in the order of their positions. It must return only
/// the first row. The condition can be false for a later row that the query
/// selects, so it does not select each event of the query.
///
/// The condition has the same form as the condition of [`push_selected`], but
/// the items without tags get a different comparison. The comparison with the
/// kinds of such an item makes PostgreSQL read each row after the position
/// until it finds a kind of the item. If no such row follows, PostgreSQL reads
/// the log to its end. Thus the condition gets the first position of each
/// kind of these items from the index on the kind and the position. Then it
/// compares the position of the row with these positions.
///
/// All items without tags share one comparison, because PostgreSQL can use
/// only one such comparison to find the row in the primary key. With one
/// comparison for each item, PostgreSQL read the log to its end again. An
/// item with tags keeps the comparison of [`push_selected`], and a query that
/// has only such items gets the condition of [`push_selected`].
///
/// The function binds the kinds, the tags, and the position as parameters of
/// the statement. It writes no text of the query into the statement.
pub(crate) fn push_first_selected_after(
    statement: &mut QueryBuilder<Postgres>,
    query: &Query,
    position: i64,
) {
    statement.push("(FALSE");
    for item in query.items().iter().filter(|item| has_tags(item)) {
        statement.push(" OR ");
        push_selected_by_item(statement, item);
    }
    let kinds = kinds_without_tags(query);
    if !kinds.is_empty() {
        statement.push(" OR ");
        push_first_of_each_kind_after(statement, kinds, position);
    }
    statement.push(")");
}

/// Adds the comparison of a row with the kinds and the tags of an item
fn push_selected_by_item(statement: &mut QueryBuilder<Postgres>, item: &QueryItem) {
    statement
        .push("(kind = ANY(")
        .push_bind(kinds_of(item))
        .push(") AND tags @> ")
        .push_bind(tags_of(item))
        .push(")");
}

/// Adds the comparison of the position of a row with the first position of
/// each kind after a position
///
/// One lookup for each kind gets the first position of that kind after the
/// position. The lookup compares the kind with an array of one kind, and it
/// asks for the order of the kind and the position. Only the index on the
/// kind and the position gives this order. In each measured state of the
/// table, PostgreSQL then read that index from its root to one leaf for each
/// kind. Some of these states had statistics that were out of date.
///
/// A lookup with a plain comparison of the kind and the order of the position
/// is not sufficient. In some of these states, PostgreSQL read the primary
/// key to the end of the log for it.
///
/// A kind without a later event gives `NULL` in place of a position. No
/// position is equal to `NULL`, so the comparison selects no row if no kind
/// has a later event. For a row that it does not select, the value of the
/// comparison can be `NULL` and not false. Thus a statement cannot select
/// the other rows with `NOT`.
fn push_first_of_each_kind_after(
    statement: &mut QueryBuilder<Postgres>,
    kinds: Vec<&str>,
    position: i64,
) {
    statement
        .push(concat!(
            "position = ANY(ARRAY(SELECT (",
            "SELECT e.position FROM evan_events e ",
            "WHERE e.kind = ANY(ARRAY[kk]) AND e.position > "
        ))
        .push_bind(position)
        .push(" ORDER BY e.kind, e.position LIMIT 1) FROM unnest(")
        .push_bind(kinds)
        .push(") AS kk))");
}

/// Returns `true` if an item has one tag or more
fn has_tags(item: &QueryItem) -> bool {
    !item.tags().is_empty()
}

/// Returns each kind of the items without tags of a query one time, as the
/// texts that a statement binds
///
/// Two items can have the same kind. The lookup reads the index one time for
/// each text, so the function removes the copies.
fn kinds_without_tags(query: &Query) -> Vec<&str> {
    let mut kinds: Vec<&str> = query
        .items()
        .iter()
        .filter(|item| !has_tags(item))
        .flat_map(|item| item.kinds().iter().map(Kind::get))
        .collect();
    kinds.sort_unstable();
    kinds.dedup();

    kinds
}

/// Returns the kinds of an item as the texts that a statement binds
fn kinds_of(item: &QueryItem) -> Vec<&str> {
    item.kinds().iter().map(Kind::get).collect()
}

/// Returns the tags of an item as the texts that a statement binds
fn tags_of(item: &QueryItem) -> Vec<&str> {
    item.tags().iter().map(Tag::get).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{Kind, Query, QueryItem, Tag};
    use sqlx::{Postgres, QueryBuilder};

    use super::{kinds_without_tags, push_first_selected_after, push_selected};

    #[test]
    fn kinds_without_tags_with_a_kind_in_two_items_returns_the_kind_one_time() {
        let closed_or_renamed = QueryItem::builder()
            .kinds([Kind::new("account.closed"), Kind::new("account.renamed")])
            .build();
        let opened_or_renamed = QueryItem::builder()
            .kinds([Kind::new("account.opened"), Kind::new("account.renamed")])
            .build();
        let query = Query::any_of([closed_or_renamed, opened_or_renamed]);

        let kinds = kinds_without_tags(&query);

        assert_eq!(
            kinds,
            ["account.closed", "account.opened", "account.renamed"]
        );
    }

    #[test]
    fn push_first_selected_after_with_only_items_with_tags_adds_the_condition_of_push_selected() {
        let item = QueryItem::builder()
            .kinds([Kind::new("account.opened")])
            .tags([Tag::new("account:123")])
            .build();
        let query = Query::any_of([item]);
        let mut selected = QueryBuilder::<Postgres>::new("");
        push_selected(&mut selected, &query);
        let mut statement = QueryBuilder::<Postgres>::new("");

        push_first_selected_after(&mut statement, &query, 0);

        assert_eq!(statement.into_string(), selected.into_string());
    }
}
