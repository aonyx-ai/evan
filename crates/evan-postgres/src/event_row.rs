//! A row of the table of events

use std::time::{Duration, SystemTime};

use evan::{Event, EventId, RecordedEvent, Tag};
use sqlx::FromRow;
use sqlx::types::Uuid;

/// Gives the columns that each statement that reads events selects, as the
/// text between `SELECT` and `FROM`
///
/// The statement selects the time of recording as the number of
/// microseconds since the Unix epoch. PostgreSQL keeps a time with this
/// precision, so the number loses nothing. The crate can then decode the
/// time as an integer, without a package for dates and times.
///
/// The text is a macro and not a constant, because `concat!` builds the
/// constant statements from it.
macro_rules! event_columns {
    () => {
        "position, id, kind, tags, payload, metadata, \
         (EXTRACT(EPOCH FROM recorded_at) * 1000000)::BIGINT AS recorded_at"
    };
}

pub(crate) use event_columns;

/// A row of the table of events, as a statement of the crate reads it
///
/// Each statement that reads events selects the columns of
/// [`event_columns`]. This type decodes these columns in one place. Thus
/// each reader of the crate builds an event in the same way.
#[derive(Debug, FromRow)]
pub(crate) struct EventRow {
    /// The position of the event in the table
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
    ///
    /// The column has the empty value as its default. Thus a row that the
    /// table held before it had the column has empty metadata.
    metadata: Vec<u8>,

    /// The time at which the database recorded the event, as the number of
    /// microseconds since the Unix epoch
    ///
    /// A row that the table held before it had the column has no time.
    recorded_at: Option<i64>,
}

impl EventRow {
    /// Returns the position of the row and the event that the row holds
    ///
    /// The position stays inside the crate. A reader uses it to find the
    /// next event, and it gives only the event to the application.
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

/// Returns the time that is a number of microseconds after the Unix epoch
///
/// A negative number gives a time before the epoch. The function returns
/// `None` when the system cannot hold the time, which occurs only for a time
/// that is thousands of years away.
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

    use std::time::{Duration, SystemTime};

    use evan::{Event, EventId, Tag};
    use sqlx::types::Uuid;

    use super::EventRow;

    fn row() -> EventRow {
        row_recorded_at(None)
    }

    fn row_recorded_at(recorded_at: Option<i64>) -> EventRow {
        EventRow {
            position: 7,
            id: Uuid::from_bytes([0x67; 16]),
            kind: "account.opened".to_owned(),
            tags: vec!["user:ada".to_owned(), "account:123".to_owned()],
            payload: vec![0xff, 0x00],
            metadata: vec![0x80, 0x01],
            recorded_at,
        }
    }

    #[expect(
        deprecated,
        reason = "The tests read the time, and the type of the time is not stable yet."
    )]
    fn time_of(row: EventRow) -> Option<SystemTime> {
        let (_, recorded) = row.into_position_and_event();

        recorded.recorded_at()
    }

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

    #[test]
    fn into_position_and_event_before_the_epoch_returns_the_time_before_it() {
        let row = row_recorded_at(Some(-1_500_000));

        let recorded_at = time_of(row);

        assert_eq!(
            recorded_at,
            Some(SystemTime::UNIX_EPOCH - Duration::from_micros(1_500_000))
        );
    }

    #[test]
    fn into_position_and_event_returns_the_event_of_the_columns() {
        let expected = Event::builder()
            .id(EventId::from_bytes([0x67; 16]))
            .kind("account.opened")
            .tags([Tag::new("account:123"), Tag::new("user:ada")])
            .payload(vec![0xff, 0x00])
            .metadata(vec![0x80, 0x01])
            .build();

        let (_, recorded) = row().into_position_and_event();

        assert_eq!(recorded.into_event(), expected);
    }

    #[test]
    fn into_position_and_event_returns_the_position_of_the_row() {
        let (position, _) = row().into_position_and_event();

        assert_eq!(position, 7);
    }

    #[test]
    fn into_position_and_event_with_a_time_returns_the_time_after_the_epoch() {
        let row = row_recorded_at(Some(1_796_585_115_000_001));

        let recorded_at = time_of(row);

        assert_eq!(
            recorded_at,
            Some(SystemTime::UNIX_EPOCH + Duration::from_micros(1_796_585_115_000_001))
        );
    }

    #[test]
    fn into_position_and_event_without_a_time_returns_no_time() {
        let recorded_at = time_of(row());

        assert_eq!(recorded_at, None);
    }
}
