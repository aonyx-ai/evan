//! An event and the parts that it carries

mod event_id;
mod kind;
mod payload;

use bon::Builder;
use getset::{CopyGetters, Getters};

pub use self::event_id::{EventId, ParseEventIdError};
pub use self::kind::Kind;
pub use self::payload::Payload;

/// A fact that an application records, as a kind and an encoded payload
///
/// The kind tells a reader what happened, and the payload holds the details in
/// the encoding that the application chose. Evan interprets neither of them. So
/// a reader that does not know the types of the application can still carry an
/// event and show its kind. Evan does not check that the payload agrees with
/// the kind. The application encodes and decodes both together.
///
/// Each event has an id. The builder gives a new event a random id, so two
/// events that the application builds are different, also with the same kind
/// and payload. A clone of an event is the same event, with the same id. A
/// log records an event with a given id only one time. Thus an application
/// can append the same event again after an error, and the log does not
/// contain it two times.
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

    /// The details of the event, in the encoding that the application chose
    #[builder(into)]
    #[getset(get = "pub")]
    payload: Payload,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::{Event, EventId};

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
    fn payload_with_binary_bytes_returns_the_same_bytes() {
        let event = Event::builder()
            .kind("account.opened")
            .payload(vec![0xff, 0x00, 0x80])
            .build();

        let payload = event.payload();

        assert_eq!(payload.get(), [0xff, 0x00, 0x80]);
    }
}
