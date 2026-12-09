//! The row of an event, as a statement of the crate reads it
//!
//! The query of Laravel cannot read an array, so each statement reads the
//! tags as JSON. It reads the time of recording as microseconds after the
//! Unix epoch. Thus the type of the time of the database stays out of the
//! crate.

use std::time::{Duration, SystemTime};

use evan::{Event, EventId, RecordedEvent, Tag};
use laravel::Result;
use laravel::db::{FromRow, Json, Row};
use uuid::Uuid;

/// Expands to the columns that a statement selects for an [`EventRow`]
macro_rules! event_columns {
    () => {
        "position, id, kind, to_jsonb(tags) AS tags, payload, metadata, \
         (EXTRACT(EPOCH FROM recorded_at) * 1000000)::BIGINT AS recorded_at"
    };
}

pub(crate) use event_columns;

/// An event of the log with its position
#[derive(Debug)]
pub(crate) struct EventRow {
    /// The position of the event in the log
    position: i64,

    /// The id of the event
    id: Uuid,

    /// The kind of the event
    kind: String,

    /// The tags of the event
    tags: Vec<String>,

    /// The payload of the event
    payload: Vec<u8>,

    /// The metadata of the event
    metadata: Vec<u8>,

    /// The time of recording in microseconds after the Unix epoch, or `None`
    /// for an event from before the column
    recorded_at: Option<i64>,
}

impl EventRow {
    /// Returns the position and the recorded event of the row
    pub(crate) fn into_position_and_event(self) -> (i64, RecordedEvent) {
        let Self {
            position,
            id,
            kind,
            tags,
            payload,
            metadata,
            recorded_at,
        } = self;
        let event = Event::builder()
            .id(EventId::from_bytes(id.into_bytes()))
            .kind(kind)
            .tags(tags.into_iter().map(Tag::new))
            .payload(payload)
            .metadata(metadata)
            .build();
        let recorded = RecordedEvent::builder()
            .event(event)
            .maybe_recorded_at(recorded_at.and_then(time_after_epoch))
            .build();

        (position, recorded)
    }
}

impl FromRow for EventRow {
    fn from_row(row: &Row) -> Result<Self> {
        let Json(tags) = row.try_get::<Json<Vec<String>>>("tags")?;

        Ok(Self {
            position: row.try_get("position")?,
            id: row.try_get("id")?,
            kind: row.try_get("kind")?,
            tags,
            payload: row.try_get("payload")?,
            metadata: row.try_get("metadata")?,
            recorded_at: row.try_get("recorded_at")?,
        })
    }
}

/// Returns the time that is a number of microseconds after the Unix epoch
///
/// Returns `None` if the system time cannot hold the time.
fn time_after_epoch(microseconds: i64) -> Option<SystemTime> {
    let distance = Duration::from_micros(microseconds.unsigned_abs());
    if microseconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(distance)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(distance)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::EventRow;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<EventRow>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<EventRow>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<EventRow>();
    }
}
