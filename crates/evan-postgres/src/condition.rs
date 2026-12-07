//! The condition of a statement that tells if a query selects an event
//!
//! Three statements of the crate select events with a query. They are the
//! read of a selection, the insert of its guard, and the read of a
//! transactional subscription. A query holds a set of items, so the text of
//! the condition depends on the number of its items. This module writes
//! that text in one place. Thus each statement selects the same events.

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
        statement
            .push(" OR (kind = ANY(")
            .push_bind(kinds_of(item))
            .push(") AND tags @> ")
            .push_bind(tags_of(item))
            .push(")");
    }
    statement.push(")");
}

/// Returns the kinds of an item as the texts that a statement binds
fn kinds_of(item: &QueryItem) -> Vec<&str> {
    item.kinds().iter().map(Kind::get).collect()
}

/// Returns the tags of an item as the texts that a statement binds
fn tags_of(item: &QueryItem) -> Vec<&str> {
    item.tags().iter().map(Tag::get).collect()
}
