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

/// Adds the condition that a query selects a row, for the read of a
/// selection
///
/// PROTOTYPE for aonyx-ai/evan#102, never merged. With the table of tags, an
/// item with one tag gets its positions from that table, as an array. Each
/// other item keeps the comparison of [`push_selected`].
pub(crate) fn push_selected_for_read(statement: &mut QueryBuilder<Postgres>, query: &Query) {
    if !crate::timings::reads_tags_table() {
        push_selected(statement, query);
        return;
    }

    statement.push("(FALSE");
    for item in query.items() {
        let tags = tags_of(item);
        if let [tag] = tags.as_slice() {
            statement
                .push(" OR position = ANY(ARRAY(SELECT position FROM evan_event_tags WHERE tag = ")
                .push_bind(*tag)
                .push(" AND kind = ANY(")
                .push_bind(kinds_of(item))
                .push(")))");
        } else {
            statement
                .push(" OR (kind = ANY(")
                .push_bind(kinds_of(item))
                .push(") AND tags @> ")
                .push_bind(tags)
                .push(")");
        }
    }
    statement.push(")");
}

/// Adds the condition that the log holds no event after a position that a
/// query selects
///
/// PROTOTYPE for aonyx-ai/evan#102, never merged. With the table of tags, an
/// item with one tag reads the primary key of that table. Each other item
/// reads `evan_events`, as today.
pub(crate) fn push_none_selected_after(
    statement: &mut QueryBuilder<Postgres>,
    query: &Query,
    position: i64,
) {
    if !crate::timings::reads_tags_table() {
        statement
            .push("NOT EXISTS (SELECT 1 FROM evan_events WHERE position > ")
            .push_bind(position)
            .push(" AND ");
        push_selected(statement, query);
        statement.push(")");
        return;
    }

    statement.push("(TRUE");
    for item in query.items() {
        let tags = tags_of(item);
        if let [tag] = tags.as_slice() {
            statement
                .push(" AND NOT EXISTS (SELECT 1 FROM evan_event_tags WHERE tag = ")
                .push_bind(*tag)
                .push(" AND kind = ANY(")
                .push_bind(kinds_of(item))
                .push(") AND position > ")
                .push_bind(position)
                .push(")");
        } else {
            statement
                .push(" AND NOT EXISTS (SELECT 1 FROM evan_events WHERE position > ")
                .push_bind(position)
                .push(" AND kind = ANY(")
                .push_bind(kinds_of(item))
                .push(") AND tags @> ")
                .push_bind(tags)
                .push(")");
        }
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
