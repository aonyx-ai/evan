//! PROTOTYPE for aonyx-ai/evan#83: the positions of the events that a query
//! selects, read from the table of tags
//!
//! Each statement that selects events with a query gets a subquery that
//! returns the positions of the selected events after a position. An item
//! with tags reads `evan_event_tags` for its first tag, joins the table once
//! for each other tag, and joins `evan_events` for the kind. An item without
//! tags reads `evan_events_kind_position_idx`. The items are joined with
//! `UNION ALL`, so a position can repeat.

use evan::{Kind, Query, QueryItem, Tag};
use sqlx::{Postgres, QueryBuilder};

/// Adds a subquery that returns the positions after `after` that the query
/// selects
pub(crate) fn push_selected_positions(
    statement: &mut QueryBuilder<Postgres>,
    query: &Query,
    after: i64,
) {
    statement.push("(SELECT NULL::BIGINT AS position WHERE FALSE");
    for item in query.items() {
        statement.push(" UNION ALL ");
        push_item(statement, item, after);
    }
    statement.push(")");
}

fn push_item(statement: &mut QueryBuilder<Postgres>, item: &QueryItem, after: i64) {
    let tags = tags_of(item);
    let Some((first, others)) = tags.split_first() else {
        statement
            .push("SELECT position FROM evan_events WHERE kind = ANY(")
            .push_bind(kinds_of(item))
            .push(") AND position > ")
            .push_bind(after);
        return;
    };

    statement.push("SELECT t0.position FROM evan_event_tags t0");
    for (index, tag) in others.iter().enumerate() {
        let alias = index + 1;
        statement
            .push(format!(" JOIN evan_event_tags t{alias} ON t{alias}.position = t0.position AND t{alias}.tag = "))
            .push_bind(*tag);
    }
    statement
        .push(" JOIN evan_events e ON e.position = t0.position WHERE t0.tag = ")
        .push_bind(*first)
        .push(" AND t0.position > ")
        .push_bind(after)
        .push(" AND e.kind = ANY(")
        .push_bind(kinds_of(item))
        .push(")");
}

fn kinds_of(item: &QueryItem) -> Vec<&str> {
    item.kinds().iter().map(Kind::get).collect()
}

fn tags_of(item: &QueryItem) -> Vec<&str> {
    item.tags().iter().map(Tag::get).collect()
}
