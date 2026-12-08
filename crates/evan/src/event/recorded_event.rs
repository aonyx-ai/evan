//! An event as a store returns it

use std::time::SystemTime;

use bon::Builder;
use getset::Getters;

use super::Event;

/// An event that a store recorded, with the time of the recording
///
/// An application builds an [`Event`] and appends it to a log. Each read of
/// the log returns a `RecordedEvent`. It holds the event that the
/// application appended, and what the store added when it recorded the
/// event.
///
/// The two types are apart, because only a store knows what it adds. No
/// append takes a recorded event. Thus an application cannot give a time of
/// recording to the log. To keep a time that the application knows, put it
/// into the payload of the event.
///
/// # The Time of Recording
///
/// A store takes the time from its own clock when it records the event, and
/// each read of the event returns that time. An event that a store recorded
/// before it kept the time has no time.
///
/// The type of the time is not stable. A later release makes the time
/// mandatory, and [`recorded_at`] then returns a time that is not optional.
///
/// # Stores
///
/// Only an implementation of [`Store`] builds a recorded event. It gives the
/// builder the event that it received, and the time that it recorded.
///
/// [`recorded_at`]: Self::recorded_at
/// [`Store`]: crate::Store
///
/// # Examples
///
/// A read of the log returns the event that the application appended:
///
/// ```
/// use evan::memory::Store;
/// use evan::{Event, Log};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let log = Log::new(Store::new());
/// let opened = Event::builder().kind("account.opened").payload(b"{}").build();
/// log.append(opened.clone()).await?;
///
/// let recorded = log.find(opened.id()).await?;
///
/// assert_eq!(recorded.as_ref().map(|recorded| recorded.event()), Some(&opened));
/// # Ok(())
/// # }
/// ```
///
/// A store builds a recorded event from the event and its time:
///
/// ```
/// use std::time::SystemTime;
///
/// use evan::{Event, RecordedEvent};
///
/// let event = Event::builder().kind("account.opened").payload(b"{}").build();
///
/// let recorded = RecordedEvent::builder()
///     .event(event.clone())
///     .recorded_at(SystemTime::now())
///     .build();
///
/// assert_eq!(recorded.event(), &event);
/// ```
#[derive(Clone, Eq, PartialEq, Debug, Builder, Getters)]
pub struct RecordedEvent {
    /// The event that the application appended
    #[getset(get = "pub")]
    event: Event,

    /// The time at which the store recorded the event
    ///
    /// A store gives no time for an event that it recorded before it kept
    /// the time.
    recorded_at: Option<SystemTime>,
}

impl RecordedEvent {
    /// Returns the event that the application appended, and drops what the
    /// store added
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Event, RecordedEvent};
    ///
    /// let event = Event::builder().kind("account.opened").payload(b"{}").build();
    /// let recorded = RecordedEvent::builder().event(event.clone()).build();
    ///
    /// assert_eq!(recorded.into_event(), event);
    /// ```
    #[must_use]
    pub fn into_event(self) -> Event {
        self.event
    }

    /// Returns the time at which the store recorded the event
    ///
    /// `None` tells that the store recorded the event before it kept the
    /// time.
    ///
    /// The type of the time is not stable. A later release makes the time
    /// mandatory, and the function then returns a time that is not optional.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::SystemTime;
    ///
    /// use evan::{Event, RecordedEvent};
    ///
    /// let event = Event::builder().kind("account.opened").payload(b"{}").build();
    /// let now = SystemTime::now();
    /// let recorded = RecordedEvent::builder().event(event).recorded_at(now).build();
    ///
    /// #[expect(deprecated, reason = "The type of the time is not stable yet.")]
    /// let recorded_at = recorded.recorded_at();
    ///
    /// assert_eq!(recorded_at, Some(now));
    /// ```
    #[deprecated(
        note = "the type of the time is not stable: a later release makes the time mandatory, \
                see https://github.com/aonyx-ai/evan/issues/52"
    )]
    #[must_use]
    pub const fn recorded_at(&self) -> Option<SystemTime> {
        self.recorded_at
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::time::{Duration, SystemTime};

    use super::{Event, RecordedEvent};

    fn opened() -> Event {
        Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .build()
    }

    #[test]
    #[expect(
        deprecated,
        reason = "The test reads the time, and the type of the time is not stable yet."
    )]
    fn build_with_recorded_at_keeps_the_time() {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1);

        let recorded = RecordedEvent::builder()
            .event(opened())
            .recorded_at(time)
            .build();

        assert_eq!(recorded.recorded_at(), Some(time));
    }

    #[test]
    #[expect(
        deprecated,
        reason = "The test reads the time, and the type of the time is not stable yet."
    )]
    fn build_without_recorded_at_gives_no_time() {
        let recorded = RecordedEvent::builder().event(opened()).build();

        let recorded_at = recorded.recorded_at();

        assert_eq!(recorded_at, None);
    }

    #[test]
    fn event_returns_the_event_of_the_builder() {
        let event = opened();

        let recorded = RecordedEvent::builder().event(event.clone()).build();

        assert_eq!(recorded.event(), &event);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<RecordedEvent>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<RecordedEvent>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<RecordedEvent>();
    }

    #[test]
    fn into_event_returns_the_event_of_the_builder() {
        let event = opened();
        let recorded = RecordedEvent::builder().event(event.clone()).build();

        let returned = recorded.into_event();

        assert_eq!(returned, event);
    }
}
