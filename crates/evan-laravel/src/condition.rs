//! The condition that selects the events of a query
//!
//! A query has items, and each item selects the events with one of its kinds
//! and with all of its tags. The condition is the disjunction of the items.
//! It starts with `FALSE`, so a query without items selects no event. An
//! item without kinds compares the kind with an empty array, and it selects
//! no event either.

use evan::{Kind, Query, QueryItem, Tag};

use crate::statement::Statement;

/// Adds the condition that selects the events of a query to a statement
///
/// The condition is in parentheses, so the caller can join it to other
/// conditions with `AND`.
pub(crate) fn push_selected(statement: &mut Statement, query: &Query) {
    statement.push("(FALSE");
    for item in query.items() {
        statement
            .push(" OR (kind = ANY(")
            .push_text_array(kinds_of(item))
            .push(") AND tags @> ")
            .push_text_array(tags_of(item))
            .push(")");
    }
    statement.push(")");
}

/// Returns the kinds of an item as text
fn kinds_of(item: &QueryItem) -> impl Iterator<Item = &str> {
    item.kinds().iter().map(Kind::get)
}

/// Returns the tags of an item as text
fn tags_of(item: &QueryItem) -> impl Iterator<Item = &str> {
    item.tags().iter().map(Tag::get)
}
