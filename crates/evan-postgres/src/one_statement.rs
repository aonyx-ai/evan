//! PROTOTYPE, never merged: an append that sends one message to the database
//!
//! The decision ticket "Can an append take the lock, insert, and commit with
//! one statement?" asks what an append gains when it does not send `BEGIN`,
//! the lock, the insert, and `COMMIT` as four statements. This module holds
//! three rough answers. The environment variable `EVAN_APPEND` selects one of
//! them for each append that owns its transaction:
//!
//! - `string` sends the statements of today as one string, in one message of
//!   the simple query protocol. PostgreSQL runs the string as one
//!   transaction, and it commits at the end of the string. The protocol has
//!   no parameters, so the string holds each value as text.
//! - `single` sends one statement with parameters. A common table expression
//!   takes the lock before the insert. The condition of a conditional append
//!   is part of the same statement, so it reads the snapshot from before the
//!   wait for the lock.
//! - `function` is `single`, but the condition calls the function
//!   `evan_selected_after` for each item of the query. A volatile function
//!   reads a new snapshot, which is taken after the wait for the lock.
//!
//! Each other value, and no value, keeps the append of today.

#![allow(
    clippy::missing_docs_in_private_items,
    clippy::missing_errors_doc,
    reason = "The module is a prototype."
)]

use std::fmt::Write as _;
use std::sync::OnceLock;

use evan::{AppendOutcome, Event, Kind, Query, QueryItem, Tag};
use sqlx::types::Uuid;
use sqlx::{AssertSqlSafe, PgPool, Postgres, QueryBuilder};

use crate::timestamp::Timestamp;
use crate::timings::{self, Laps};

/// The key of the lock of the log, as `lock.rs` defines it
const LOCK_KEY: i64 = 0x6576_616E;

/// The function that the variant `function` calls for each item of a query
pub const CREATE_FUNCTION: &str = "
    CREATE OR REPLACE FUNCTION evan_selected_after(BIGINT, TEXT[], TEXT[])
    RETURNS BOOLEAN LANGUAGE plpgsql VOLATILE AS $$
    BEGIN
        RETURN EXISTS (
            SELECT 1 FROM evan_events
            WHERE position > $1 AND kind = ANY($2) AND tags @> $3
        );
    END $$
";

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub(crate) enum Variant {
    Today,
    String,
    Single,
    Function,
}

/// Returns the variant that `EVAN_APPEND` selects
pub(crate) fn variant() -> Variant {
    static VARIANT: OnceLock<Variant> = OnceLock::new();

    *VARIANT.get_or_init(|| match std::env::var("EVAN_APPEND").as_deref() {
        Ok("string") => Variant::String,
        Ok("single") => Variant::Single,
        Ok("function") => Variant::Function,
        Ok(_) | Err(_) => Variant::Today,
    })
}

/// Records an event with one message, without a condition
pub(crate) async fn record(pool: &PgPool, event: &Event) -> Result<(), sqlx::Error> {
    let recorded_at = Timestamp::new(event.recorded_at())?;
    let mut laps = Laps::start();

    match variant() {
        Variant::String => {
            let mut statement = String::from(STRING_HEAD);
            statement.push_str(
                "INSERT INTO evan_events (id, kind, tags, payload, metadata, recorded_at) VALUES (",
            );
            push_event(&mut statement, event, recorded_at);
            statement.push_str(") ON CONFLICT (id) DO NOTHING");
            sqlx::raw_sql(AssertSqlSafe(statement)).execute(pool).await?;
        }
        Variant::Today | Variant::Single | Variant::Function => {
            let tags: Vec<&str> = event.tags().iter().map(Tag::get).collect();
            sqlx::query(
                "WITH lock AS MATERIALIZED (SELECT pg_advisory_xact_lock($7))
                 INSERT INTO evan_events (id, kind, tags, payload, metadata, recorded_at)
                 SELECT $1, $2, $3, $4, $5, $6 FROM lock
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(Uuid::from_bytes(event.id().to_bytes()))
            .bind(event.kind().get())
            .bind(tags)
            .bind(event.payload().get())
            .bind(event.metadata().get())
            .bind(recorded_at)
            .bind(LOCK_KEY)
            .execute(pool)
            .await?;
        }
    }

    laps.timings.insert = laps.lap();
    timings::record(laps.timings);

    Ok(())
}

/// Records an event with one message, unless the table holds a selected
/// event after a position
///
/// If the message records nothing, a second statement reads if the table
/// holds the id of the event, as the append of today does. The variant
/// `string` reads it in the same string. The other variants read it after
/// the commit, in a second round trip.
pub(crate) async fn record_unless_selected(
    pool: &PgPool,
    event: &Event,
    query: &Query,
    position: i64,
) -> Result<AppendOutcome, sqlx::Error> {
    let recorded_at = Timestamp::new(event.recorded_at())?;
    let id = Uuid::from_bytes(event.id().to_bytes());
    let mut laps = Laps::start();

    let recorded = match variant() {
        Variant::String => {
            let statement = conditional_string(event, recorded_at, query, position);
            let rows = sqlx::raw_sql(AssertSqlSafe(statement)).fetch_all(pool).await?;
            laps.timings.insert = laps.lap();

            let Some(last) = rows.last() else {
                return Err(sqlx::Error::RowNotFound);
            };
            rows.len() == 3 || sqlx::Row::try_get::<bool, _>(last, 0)?
        }
        variant @ (Variant::Today | Variant::Single | Variant::Function) => {
            let inserted = conditional_statement(variant, event, recorded_at, query, position)
                .build()
                .execute(pool)
                .await?
                .rows_affected();
            laps.timings.insert = laps.lap();

            if inserted > 0 {
                true
            } else {
                let exists = sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS (SELECT 1 FROM evan_events WHERE id = $1)",
                )
                .bind(id)
                .fetch_one(pool)
                .await?;
                laps.timings.exists = laps.lap();
                exists
            }
        }
    };
    timings::record(laps.timings);

    if recorded {
        return Ok(AppendOutcome::Recorded);
    }

    Ok(AppendOutcome::SelectionOutdated)
}

/// The start of each string: the isolation level and the lock of the log
///
/// The string has no `BEGIN` and no `COMMIT`. PostgreSQL runs a string of
/// several statements as one transaction, commits it at the end, and rolls
/// it back when a statement fails. Thus a failed statement leaves no open
/// transaction on the connection.
const STRING_HEAD: &str = "SET TRANSACTION ISOLATION LEVEL READ COMMITTED; \
     SELECT pg_advisory_xact_lock(1702257006); ";

/// Returns the string of a conditional append
///
/// The insert returns a row when it records the event. Thus the string
/// returns three rows after an insert and two rows without one. The last row
/// tells if the table holds the id of the event.
fn conditional_string(
    event: &Event,
    recorded_at: Timestamp,
    query: &Query,
    position: i64,
) -> String {
    let mut statement = String::from(STRING_HEAD);
    statement.push_str(
        "INSERT INTO evan_events (id, kind, tags, payload, metadata, recorded_at) SELECT ",
    );
    push_event(&mut statement, event, recorded_at);
    let _ = write!(
        statement,
        " WHERE NOT EXISTS (SELECT 1 FROM evan_events WHERE position > {position} AND (FALSE"
    );
    for item in query.items() {
        statement.push_str(" OR (kind = ANY(");
        push_texts(&mut statement, item.kinds().iter().map(Kind::get));
        statement.push_str(") AND tags @> ");
        push_texts(&mut statement, item.tags().iter().map(Tag::get));
        statement.push(')');
    }
    let _ = write!(
        statement,
        ")) AND ({position} = 0 OR EXISTS (SELECT 1 FROM evan_events WHERE position = {position})) \
         ON CONFLICT (id) DO NOTHING RETURNING 1; \
         SELECT EXISTS (SELECT 1 FROM evan_events WHERE id = '{}'::uuid)",
        Uuid::from_bytes(event.id().to_bytes())
    );

    statement
}

/// Returns the one statement of a conditional append, with parameters
fn conditional_statement(
    variant: Variant,
    event: &Event,
    recorded_at: Timestamp,
    query: &Query,
    position: i64,
) -> QueryBuilder<Postgres> {
    let tags: Vec<&str> = event.tags().iter().map(Tag::get).collect();

    let mut statement = QueryBuilder::new("WITH lock AS MATERIALIZED (SELECT pg_advisory_xact_lock(");
    statement
        .push_bind(LOCK_KEY)
        .push(")) INSERT INTO evan_events (id, kind, tags, payload, metadata, recorded_at) SELECT ")
        .push_bind(Uuid::from_bytes(event.id().to_bytes()))
        .push(", ")
        .push_bind(event.kind().get())
        .push(", ")
        .push_bind(tags)
        .push(", ")
        .push_bind(event.payload().get())
        .push(", ")
        .push_bind(event.metadata().get())
        .push(", ")
        .push_bind(recorded_at)
        .push(" FROM lock WHERE ");
    if variant == Variant::Function {
        statement.push("TRUE");
        for item in query.items() {
            statement
                .push(" AND NOT evan_selected_after(")
                .push_bind(position)
                .push(", ")
                .push_bind(kinds_of(item))
                .push(", ")
                .push_bind(tags_of(item))
                .push(")");
        }
    } else {
        statement
            .push("NOT EXISTS (SELECT 1 FROM evan_events WHERE position > ")
            .push_bind(position)
            .push(" AND ");
        crate::condition::push_selected(&mut statement, query);
        statement.push(")");
    }
    statement
        .push(" AND (")
        .push_bind(position)
        .push(" = 0 OR EXISTS (SELECT 1 FROM evan_events WHERE position = ")
        .push_bind(position)
        .push(")) ON CONFLICT (id) DO NOTHING");

    statement
}

fn kinds_of(item: &QueryItem) -> Vec<&str> {
    item.kinds().iter().map(Kind::get).collect()
}

fn tags_of(item: &QueryItem) -> Vec<&str> {
    item.tags().iter().map(Tag::get).collect()
}

/// Adds the six values of an event as text
fn push_event(statement: &mut String, event: &Event, recorded_at: Timestamp) {
    let _ = write!(statement, "'{}'::uuid, ", Uuid::from_bytes(event.id().to_bytes()));
    push_text(statement, event.kind().get());
    statement.push_str(", ");
    push_texts(statement, event.tags().iter().map(Tag::get));
    statement.push_str(", ");
    push_bytes(statement, event.payload().get());
    statement.push_str(", ");
    push_bytes(statement, event.metadata().get());
    let microseconds = recorded_at.microseconds();
    let _ = write!(
        statement,
        ", timestamptz '2000-01-01 00:00:00+00' + {} * interval '1 second' + {} * interval '1 microsecond'",
        microseconds.div_euclid(1_000_000),
        microseconds.rem_euclid(1_000_000)
    );
}

/// Adds bytes as text
///
/// The text holds only hexadecimal digits. Thus no value can end the text
/// early, and the string needs no rule for a quote, a backslash, or a NUL.
fn push_bytes(statement: &mut String, bytes: &[u8]) {
    statement.push_str("decode('");
    for byte in bytes {
        let _ = write!(statement, "{byte:02x}");
    }
    statement.push_str("', 'hex')");
}

/// Adds a text as its bytes in UTF-8, which PostgreSQL changes back
fn push_text(statement: &mut String, text: &str) {
    statement.push_str("convert_from(");
    push_bytes(statement, text.as_bytes());
    statement.push_str(", 'UTF8')");
}

/// Adds an array of texts
fn push_texts<'a>(statement: &mut String, texts: impl Iterator<Item = &'a str>) {
    statement.push_str("ARRAY[");
    for (index, text) in texts.enumerate() {
        if index > 0 {
            statement.push_str(", ");
        }
        push_text(statement, text);
    }
    statement.push_str("]::text[]");
}
