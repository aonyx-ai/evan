//! The port between a log and the place that keeps its events
//!
//! A [`Log`] does not keep events itself. It gives each event to a [`Store`],
//! and a [`Subscription`] reads the events back through a [`Reader`]. A
//! [`Selection`] records an event through a [`Guard`]. A crate that keeps
//! events in a new place implements these three traits. An application does
//! not call them. It uses the [`Log`], its [`Subscription`], and its
//! [`Selection`].
//!
//! [`Log`]: crate::Log
//! [`Selection`]: crate::Selection
//! [`Subscription`]: crate::Subscription

mod acknowledge_events_error;
mod append_event_error;
mod find_event_error;
mod guard;
#[cfg(test)]
pub(crate) mod offline;
mod read_event_error;
mod reader;
mod select_events_error;

use std::fmt::Debug;

use async_trait::async_trait;

pub use self::acknowledge_events_error::AcknowledgeEventsError;
pub use self::append_event_error::AppendEventError;
pub use self::find_event_error::FindEventError;
pub use self::guard::Guard;
pub use self::read_event_error::ReadEventError;
pub use self::reader::Reader;
pub use self::select_events_error::SelectEventsError;
use crate::{Event, EventId, Query, RecordedEvent, Selection, SubscriptionName};

/// A place that keeps the events of a log, such as a database
///
/// A crate implements `Store` to keep events in a new place. It also
/// implements [`Reader`], which holds the place of one subscription, and
/// [`Guard`], which holds the place of one selection. An application does
/// not call a store. It gives the store to [`Log::new`], and then it uses
/// the [`Log`].
///
/// A [`Log`] shares one store between its clones, and it calls the store
/// from several tasks at the same time. Thus a store must be `Send` and
/// `Sync`.
///
/// A [`Log`] holds its store as a trait object. A trait with a plain
/// `async fn` cannot be a trait object, so the trait uses the `async_trait`
/// macro of the `async-trait` crate. An implementation puts the same macro on
/// its `impl` block.
///
/// # Contract
///
/// A [`Log`] promises these rules to the application, so each store must
/// keep them:
///
/// - The store keeps its events in one order, the order of recording. If two
///   calls append at the same time, the store records one event first.
/// - Each [`Reader`] of the store returns the events in this one order.
/// - After `append` returns `Ok`, each reader of the store can return the
///   event. This includes a reader that existed before the call.
/// - A reader returns each event with the id, the kind, the tags, the
///   payload, and the metadata that the store received.
/// - The store takes the time of recording of each event from its own clock.
///   Each later read returns a [`RecordedEvent`] with the event that the
///   store received and this time. This includes `find` and `select`.
/// - The store records an event with a given id only one time. If it already
///   holds an event with the id of a new event, `append` records nothing and
///   returns `Ok`.
/// - `find` returns the event that the store recorded with an id, with the
///   kind, the tags, the payload, and the metadata that the store received.
///   If several appends gave the same id, this is the event of the first
///   one. `find` returns the event after `append` returned `Ok` for it, and
///   it returns `None` only if the store holds no event with the id.
/// - The store keeps the place that a reader saves under its name for as long
///   as it keeps its events. A reader with a name starts at the place that
///   the store keeps for this name.
/// - The store selects the same events as [`Query::selects`].
/// - `select` returns the events that a query selects, in the one order of
///   the store. It returns them as the store holds them at one moment. Thus
///   the result has each selected event before one place in the order, and
///   no event after that place.
/// - The [`Guard`] of a selection keeps this place. The documentation of
///   [`Guard`] gives the rules of its append.
///
/// [`Query::selects`]: crate::Query::selects
/// [`Log`]: crate::Log
/// [`Log::new`]: crate::Log::new
///
/// # Examples
///
/// This store cannot be reached. A test can use such a store to show how an
/// application handles an error of the log.
///
/// ```
/// use std::io;
///
/// use async_trait::async_trait;
/// use evan::{
///     AcknowledgeEventsError, AppendEventError, Event, EventId, FindEventError, Query,
///     ReadEventError, Reader, RecordedEvent, SelectEventsError, Selection, Store,
///     SubscriptionName,
/// };
///
/// #[derive(Debug)]
/// struct Offline;
///
/// fn refused() -> Box<io::Error> {
///     Box::new(io::Error::from(io::ErrorKind::ConnectionRefused))
/// }
///
/// #[async_trait]
/// impl Store for Offline {
///     async fn append(&self, _event: Event) -> Result<(), AppendEventError> {
///         Err(AppendEventError::StoreUnavailable { source: refused() })
///     }
///
///     async fn find(&self, _id: EventId) -> Result<Option<RecordedEvent>, FindEventError> {
///         Err(FindEventError::StoreUnavailable { source: refused() })
///     }
///
///     fn reader(&self, _name: SubscriptionName) -> Box<dyn Reader> {
///         Box::new(Offline)
///     }
///
///     async fn select(&self, _query: &Query) -> Result<Selection, SelectEventsError> {
///         Err(SelectEventsError::StoreUnavailable { source: refused() })
///     }
/// }
///
/// #[async_trait]
/// impl Reader for Offline {
///     async fn next(&mut self) -> Result<Option<RecordedEvent>, ReadEventError> {
///         Err(ReadEventError::StoreUnavailable { source: refused() })
///     }
///
///     async fn acknowledge(&mut self) -> Result<(), AcknowledgeEventsError> {
///         Err(AcknowledgeEventsError::StoreUnavailable { source: refused() })
///     }
/// }
/// ```
#[async_trait]
pub trait Store: Debug + Send + Sync {
    /// Records an event at the end of the store
    ///
    /// # Errors
    ///
    /// Returns [`AppendEventError::StoreUnavailable`] if the store cannot be
    /// reached now. Returns [`AppendEventError::StoreFailed`] for each other
    /// fault. Put the cause in the `source` of the error.
    async fn append(&self, event: Event) -> Result<(), AppendEventError>;

    /// Returns the event with an id, if the store holds it
    ///
    /// Return `Ok(None)` if the store holds no event with the id. This is
    /// not an error.
    ///
    /// # Errors
    ///
    /// Returns [`FindEventError::StoreUnavailable`] if the store cannot be
    /// reached now. Returns [`FindEventError::StoreFailed`] for each other
    /// fault. Put the cause in the `source` of the error.
    async fn find(&self, id: EventId) -> Result<Option<RecordedEvent>, FindEventError>;

    /// Returns a reader that starts at the place that the store keeps for a
    /// name
    ///
    /// If the store keeps no place for the name, the reader starts before the
    /// first event of the store.
    ///
    /// The function cannot fail, and it is not asynchronous. Thus it must not
    /// wait for input or output. A reader that needs a connection gets it in
    /// its first call to [`Reader::next`], and it can read its place then.
    fn reader(&self, name: SubscriptionName) -> Box<dyn Reader>;

    /// Returns the events that a query selects, with a guard for an append
    ///
    /// Build the result with [`Selection::builder`]. Give it the selected
    /// events in the order of the store, and a [`Guard`] that holds the query
    /// and the place where the read ended.
    ///
    /// # Errors
    ///
    /// Returns [`SelectEventsError::StoreUnavailable`] if the store cannot be
    /// reached now. Returns [`SelectEventsError::StoreFailed`] for each other
    /// fault. Put the cause in the `source` of the error.
    async fn select(&self, query: &Query) -> Result<Selection, SelectEventsError>;
}
