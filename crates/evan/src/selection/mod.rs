//! The events that a decision depends on, and the append that they guard

mod append_outcome;

use bon::Builder;
use getset::Getters;

pub use self::append_outcome::AppendOutcome;
use crate::{AppendEventError, Event, Guard, RecordedEvent};

/// The events that a query selects, as the log held them at one moment
///
/// [`Log::select`] creates a selection. An application reads the events of
/// the selection to make a decision, such as "this username is free". Then
/// it records the result of the decision with [`append`]. The log records
/// that event only if the selection is still complete.
///
/// Two tasks can select with the same query at the same time, and each one
/// can append an event that the query selects. The log then records only
/// one of the two events.
///
/// A selection is complete while the log has recorded no other event that
/// the query selects. A selection that is not complete is outdated. An
/// event that the query does not select does not change the selection, so
/// it does not stop the append.
///
/// The selection keeps its place in the log privately. It does not change
/// when the log records more events. To get the newer events, select again.
///
/// # Decisions
///
/// Choose the query so that it selects each event that can change the
/// decision. A query has one [`QueryItem`] for each rule of the decision.
/// Give the new event a kind and the tags of the item. For a username, the
/// item has the kinds that take or release a name and the tag of that name.
/// Then a second event for the same name makes the first selection
/// outdated.
///
/// If the query does not select the new event, the event does not make other
/// selections outdated. Then two tasks with the same query can both record
/// their event.
///
/// A decision can depend on more than one rule. For the booking of a seat,
/// the seat must be free, and the passenger must have no seat. Give the
/// query one item for each rule, and give the new event a kind and the tags
/// of each item. Then a second booking of the same seat makes the selection
/// outdated, and a second booking for the same passenger does the same.
///
/// Only [`append`] of a selection makes the check. [`Log::append`] records
/// its event without this check. Thus each part of the application that
/// records an event of the decision must append through a selection.
///
/// [`Log::append`]: crate::Log::append
/// [`Log::select`]: crate::Log::select
/// [`QueryItem`]: crate::QueryItem
/// [`append`]: Selection::append
///
/// # Examples
///
/// ```
/// use evan::memory::Store;
/// use evan::{AppendOutcome, Event, Kind, Log, Query, QueryItem, Tag};
///
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// let log = Log::new(Store::new());
/// let username = QueryItem::builder()
///     .kinds([Kind::new("user.registered")])
///     .tags([Tag::new("username:ada")])
///     .build();
///
/// let selection = log.select(&Query::any_of([username])).await?;
/// assert!(selection.events().is_empty());
///
/// let registered = Event::builder()
///     .kind("user.registered")
///     .tags([Tag::new("username:ada")])
///     .payload(b"{}")
///     .build();
/// let outcome = selection.append(registered).await?;
///
/// assert_eq!(outcome, AppendOutcome::Recorded);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Builder, Getters)]
pub struct Selection {
    /// The events that the query selects, in the order of recording
    ///
    /// Each one is a [`RecordedEvent`]: the event that the application
    /// appended, and the time at which the store recorded it.
    #[getset(get = "pub")]
    events: Vec<RecordedEvent>,

    /// The guard of the store, which holds the query and the place of the
    /// selection
    ///
    /// A store gives its guard to the builder. An application builds a
    /// selection only in a test.
    #[builder(with = |guard: impl Guard + 'static| Box::new(guard))]
    guard: Box<dyn Guard>,
}

impl Selection {
    /// Records an event at the end of the log if the selection is still
    /// complete
    ///
    /// The log makes the check and records the event in one step. Thus no
    /// other append can record a selected event between the two.
    ///
    /// If the log recorded a selected event after the selection was read, the
    /// function records nothing and returns
    /// [`AppendOutcome::SelectionOutdated`]. Select the events again, and
    /// decide again with the new events.
    ///
    /// The log records an event with a given id only one time. If the log
    /// already contains an event with the id of this event, the function
    /// records nothing and returns [`AppendOutcome::Recorded`]. This is also
    /// true when the selection is outdated. Thus `Recorded` does not tell
    /// that this call recorded the event.
    ///
    /// The function does not change the selection. After it recorded an event
    /// that the query selects, the selection is outdated for each other
    /// event.
    ///
    /// # Errors
    ///
    /// Returns an [`AppendEventError`] if the store cannot record the event.
    /// An error does not prove that the log did not record the event. The
    /// application has two ways to make sure:
    ///
    /// - Append a clone of the event again through the same selection.
    /// - Keep the id of the event, and decide again later with an event that
    ///   has the same id. The decision then finds its own event in the new
    ///   selection, as the example shows.
    ///
    /// Do not decide again with a new id. The new selection can contain the
    /// event of the first call, and the decision cannot tell that the event
    /// is its own. Do not use [`Log::append`] for the second append, because
    /// it makes no check.
    ///
    /// The same is true if the caller drops the future before it completes,
    /// such as after a timeout. The log can then contain the event.
    ///
    /// [`Log::append`]: crate::Log::append
    ///
    /// # Examples
    ///
    /// The caller keeps the id with its request. After an error, it calls
    /// `register` again with the same id.
    ///
    /// ```
    /// use evan::{AppendOutcome, Event, EventId, Kind, Log, Query, QueryItem, Tag};
    ///
    /// async fn register(
    ///     log: &Log,
    ///     username: &str,
    ///     id: EventId,
    /// ) -> Result<bool, Box<dyn std::error::Error>> {
    ///     let tag = Tag::new(format!("username:{username}"));
    ///     let query = Query::any_of([QueryItem::builder()
    ///         .kinds([Kind::new("user.registered")])
    ///         .tags([tag.clone()])
    ///         .build()]);
    ///     let registered = Event::builder()
    ///         .id(id)
    ///         .kind("user.registered")
    ///         .tags([tag])
    ///         .payload(b"{}")
    ///         .build();
    ///
    ///     loop {
    ///         let selection = log.select(&query).await?;
    ///         if let Some(first) = selection.events().first() {
    ///             return Ok(first.event().id() == id);
    ///         }
    ///
    ///         match selection.append(registered.clone()).await? {
    ///             AppendOutcome::Recorded => return Ok(true),
    ///             AppendOutcome::SelectionOutdated => {}
    ///         }
    ///     }
    /// }
    /// ```
    pub async fn append(&self, event: Event) -> Result<AppendOutcome, AppendEventError> {
        self.guard.append(event).await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::{AppendOutcome, Selection};
    use crate::executor::block_on;
    use crate::memory::Store;
    use crate::store::offline::Offline;
    use crate::{AppendEventError, Event, Kind, Log, Query, QueryItem, RecordedEvent};

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn query() -> Query {
        Query::any_of([QueryItem::builder()
            .kinds([Kind::new("account.opened")])
            .build()])
    }

    fn variant(error: &AppendEventError) -> &'static str {
        match error {
            AppendEventError::StoreUnavailable { .. } => "store unavailable",
            AppendEventError::StoreFailed { .. } => "store failed",
        }
    }

    #[test]
    fn append_returns_the_outcome_of_the_guard() {
        let log = Log::new(Store::new());
        let selection = block_on(log.select(&query())).expect("select should succeed");

        let outcome =
            block_on(selection.append(event("account.opened"))).expect("append should succeed");

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[test]
    fn append_with_unavailable_store_returns_the_error_of_the_guard() {
        let selection = Selection::builder()
            .events(Vec::new())
            .guard(Offline)
            .build();

        let error =
            block_on(selection.append(event("account.opened"))).expect_err("append should fail");

        assert_eq!(variant(&error), "store unavailable");
    }

    #[test]
    fn events_returns_the_events_of_the_builder() {
        let recorded = RecordedEvent::builder()
            .event(event("account.opened"))
            .build();
        let selection = Selection::builder()
            .events(vec![recorded.clone()])
            .guard(Offline)
            .build();

        let events = selection.events();

        assert_eq!(events, &[recorded]);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Selection>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Selection>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Selection>();
    }
}
