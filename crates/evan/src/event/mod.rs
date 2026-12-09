//! An event and the parts that it carries

mod event_id;
mod kind;
mod metadata;
mod payload;
mod tag;

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use bon::Builder;
use getset::{CopyGetters, Getters};

pub use self::event_id::{EventId, ParseEventIdError};
pub use self::kind::Kind;
pub use self::metadata::Metadata;
pub use self::payload::Payload;
pub use self::tag::Tag;

/// A fact that an application records, as a kind and an encoded payload
///
/// The kind tells a reader what happened, and the payload holds the details in
/// the encoding that the application chose. Evan interprets neither of them. So
/// a reader that does not know the types of the application can still carry an
/// event and show its kind. Evan does not check that the payload agrees with
/// the kind. The application makes sure that the two agree.
///
/// An event can have tags. A tag tells what the event is about, such as one
/// account, in a form that a reader can use without the payload. An
/// application can then select the events of one thing with a [`Query`].
/// Evan does not interpret a tag.
///
/// An event can have metadata, which is data about the event itself. Two
/// examples are the event that led to this event, and who asked for the
/// change. Evan does not interpret the metadata. An event that the
/// application builds without metadata has empty metadata.
///
/// Each event has an id. The builder gives a new event a random id, so two
/// events that the application builds are different, also with the same kind
/// and payload. A clone of an event is the same event, with the same id. A
/// log records an event with a given id only one time. Thus an application
/// can append the same event again after an error, and the log does not
/// contain it two times.
///
/// A log compares only the ids of two events. Thus do not give one id to two
/// different events, because the log then keeps only the first one.
///
/// An application sets the id itself when a second attempt builds the event
/// again, such as after a restart. It creates the id one time with
/// [`EventId::random`] and keeps it with its request. Then it gives the id
/// to the builder in each attempt.
///
/// # The Time of Recording
///
/// Each event has the time at which the log recorded it. The builder gives
/// a new event the current time of the clock of the system. An append
/// follows the build soon, so this time is the time of the recording for
/// most events. A store keeps the time that the event carries, and each read
/// returns it.
///
/// An application can give the builder another time when it knows a better
/// one. An example is an event that copies a fact from an external system,
/// which knows when the fact happened. The time then does not tell when the
/// log recorded the event. The application knows where it uses the time in
/// this other way.
///
/// The event keeps the time in whole microseconds, because PostgreSQL keeps
/// no smaller unit. The builder drops a smaller part of a time. So an event
/// that a store returns is equal to the event that the application
/// appended.
///
/// Nothing orders the events by their time. The order of a log is the order
/// of its appends. So two events can have times in the opposite order of
/// the log, such as after a change of the clock.
///
/// [`Query`]: crate::Query
///
/// # Examples
///
/// ```
/// use evan::Event;
///
/// let event = Event::builder()
///     .kind("account.opened")
///     .payload(br#"{"owner":"Ada"}"#)
///     .build();
///
/// assert_eq!(event.kind().get(), "account.opened");
/// ```
///
/// An event can have tags, which tell what the event is about:
///
/// ```
/// use evan::{Event, Tag};
///
/// let event = Event::builder()
///     .kind("account.opened")
///     .tags([Tag::new("account:123"), Tag::new("user:ada")])
///     .payload(br#"{"owner":"Ada"}"#)
///     .build();
///
/// assert!(event.tags().contains(&Tag::new("account:123")));
/// ```
///
/// An event can have metadata, which holds data about the event itself:
///
/// ```
/// use evan::Event;
///
/// let event = Event::builder()
///     .kind("account.opened")
///     .payload(br#"{"owner":"Ada"}"#)
///     .metadata(br#"{"asked_by":"Ada"}"#)
///     .build();
///
/// assert_eq!(event.metadata().get(), br#"{"asked_by":"Ada"}"#);
/// ```
///
/// An event can have a time of recording that the application knows:
///
/// ```
/// use std::time::{Duration, SystemTime};
///
/// use evan::Event;
///
/// let delivered_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_585_115);
///
/// let event = Event::builder()
///     .kind("installation.created")
///     .payload(b"{}")
///     .recorded_at(delivered_at)
///     .build();
///
/// assert_eq!(event.recorded_at(), delivered_at);
/// ```
#[derive(Clone, Eq, PartialEq, Debug, Builder, CopyGetters, Getters)]
#[builder(derive(Debug))]
pub struct Event {
    /// The id of the event, which is different for each event
    ///
    /// A store sets the id when it reads an event. An application usually
    /// lets the builder create a random id.
    #[builder(default = EventId::random())]
    #[getset(get_copy = "pub")]
    id: EventId,

    /// The kind of the event, which tells a reader how to decode the payload
    #[builder(into)]
    #[getset(get = "pub")]
    kind: Kind,

    /// The tags of the event, which tell what the event is about
    ///
    /// The tags are a set, so the event keeps each tag one time, and the
    /// order of the tags has no meaning. An event without tags is valid.
    #[builder(default, with = FromIterator::from_iter)]
    #[getset(get = "pub")]
    tags: BTreeSet<Tag>,

    /// The details of the event, in the encoding that the application chose
    #[builder(into)]
    #[getset(get = "pub")]
    payload: Payload,

    /// The data about the event itself, in the encoding that the application
    /// chose
    ///
    /// The metadata is empty unless the application sets it.
    #[builder(default, into)]
    #[getset(get = "pub")]
    metadata: Metadata,

    /// The time at which the log recorded the event, in whole microseconds
    ///
    /// The builder gives the current time when the application gives none.
    #[builder(
        default = whole_microseconds(SystemTime::now()),
        with = |time: SystemTime| whole_microseconds(time),
    )]
    #[getset(get_copy = "pub")]
    recorded_at: SystemTime,
}

/// Returns a time without its part that is smaller than a microsecond
///
/// The function drops the part toward the Unix epoch. So a time after the
/// epoch moves to the earlier microsecond, and a time before the epoch moves
/// to the later microsecond. The function keeps a time that is in whole
/// microseconds already.
fn whole_microseconds(time: SystemTime) -> SystemTime {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => SystemTime::UNIX_EPOCH + without_nanoseconds(after),
        Err(before) => {
            let before = without_nanoseconds(before.duration());

            SystemTime::UNIX_EPOCH.checked_sub(before).unwrap_or(time)
        }
    }
}

/// Returns a duration without its part that is smaller than a microsecond
fn without_nanoseconds(duration: Duration) -> Duration {
    Duration::new(duration.as_secs(), duration.subsec_micros() * 1_000)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::time::{Duration, SystemTime};

    use super::{Event, EventId, Tag};

    #[test]
    fn build_with_id_keeps_the_id() {
        let id = EventId::from_bytes([0x67; 16]);

        let event = Event::builder()
            .id(id)
            .kind("account.opened")
            .payload(Vec::new())
            .build();

        assert_eq!(event.id(), id);
    }

    #[test]
    fn build_with_recorded_at_after_the_epoch_drops_the_part_smaller_than_a_microsecond() {
        let time = SystemTime::UNIX_EPOCH + Duration::new(1_796_585_115, 1_234_567);

        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .recorded_at(time)
            .build();

        assert_eq!(
            event.recorded_at(),
            SystemTime::UNIX_EPOCH + Duration::new(1_796_585_115, 1_234_000)
        );
    }

    #[test]
    fn build_with_recorded_at_before_the_epoch_drops_the_part_smaller_than_a_microsecond() {
        let time = SystemTime::UNIX_EPOCH - Duration::new(5, 1_234_567);

        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .recorded_at(time)
            .build();

        assert_eq!(
            event.recorded_at(),
            SystemTime::UNIX_EPOCH - Duration::new(5, 1_234_000)
        );
    }

    #[test]
    fn build_with_repeated_tag_keeps_the_tag_one_time() {
        let event = Event::builder()
            .kind("account.opened")
            .tags([Tag::new("account:123"), Tag::new("account:123")])
            .payload(Vec::new())
            .build();

        let tags = event.tags();

        assert_eq!(tags.len(), 1);
    }

    #[test]
    fn build_with_tags_in_a_different_order_gives_equal_tags() {
        let first = Event::builder()
            .kind("account.opened")
            .tags([Tag::new("account:123"), Tag::new("user:ada")])
            .payload(Vec::new())
            .build();

        let second = Event::builder()
            .kind("account.opened")
            .tags([Tag::new("user:ada"), Tag::new("account:123")])
            .payload(Vec::new())
            .build();

        assert_eq!(first.tags(), second.tags());
    }

    #[test]
    fn build_without_id_gives_each_event_a_different_id() {
        let first = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .build();

        let second = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .build();

        assert_ne!(first.id(), second.id());
    }

    #[test]
    fn build_without_metadata_gives_empty_metadata() {
        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .build();

        let metadata = event.metadata();

        assert!(metadata.get().is_empty());
    }

    #[test]
    fn build_without_recorded_at_gives_the_current_time() {
        let before = SystemTime::now() - Duration::from_micros(1);

        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .build();
        let after = SystemTime::now();

        assert!((before..=after).contains(&event.recorded_at()));
    }

    #[test]
    fn build_without_tags_gives_an_event_without_tags() {
        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .build();

        let tags = event.tags();

        assert!(tags.is_empty());
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Event>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Event>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Event>();
    }

    #[test]
    fn kind_with_unrecognized_kind_returns_that_kind() {
        let event = Event::builder()
            .kind("Account.Future")
            .payload(Vec::new())
            .build();

        let kind = event.kind();

        assert_eq!(kind.get(), "Account.Future");
    }

    #[test]
    fn metadata_with_binary_bytes_returns_the_same_bytes() {
        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .metadata(vec![0xff, 0x00, 0x80])
            .build();

        let metadata = event.metadata();

        assert_eq!(metadata.get(), [0xff, 0x00, 0x80]);
    }

    #[test]
    fn payload_with_binary_bytes_returns_the_same_bytes() {
        let event = Event::builder()
            .kind("account.opened")
            .payload(vec![0xff, 0x00, 0x80])
            .build();

        let payload = event.payload();

        assert_eq!(payload.get(), [0xff, 0x00, 0x80]);
    }
}
