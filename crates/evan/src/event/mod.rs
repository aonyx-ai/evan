//! An event and the parts that it carries

mod kind;
mod payload;

use bon::Builder;
use getset::Getters;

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
#[derive(Clone, Eq, PartialEq, Debug, Builder, Getters)]
#[builder(derive(Debug))]
pub struct Event {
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

    use super::Event;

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
