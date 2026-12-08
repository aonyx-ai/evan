//! The part of a store that returns its events to a subscription

use std::fmt::Debug;

use async_trait::async_trait;

use super::{AcknowledgeEventsError, ReadEventError};
use crate::RecordedEvent;

/// The part of a [`Store`] that returns its events one at a time
///
/// A crate that implements [`Store`] also implements `Reader`. An application
/// does not call a reader. It calls [`Subscription::next`], and the
/// subscription calls its reader.
///
/// A reader holds a place in the events of one store. The place is private to
/// the reader and its store. Thus each store chooses how it finds the next
/// event and how it saves a place, and no other code sees a place.
///
/// # Contract
///
/// - A new reader starts at the place that the store keeps for the name of
///   the reader. If the store keeps no place for the name, the reader starts
///   before the first event of the store.
/// - The reader takes this place when the store creates it, or in its first
///   call to `next`.
/// - `next` returns each event after this place one time, in the order of
///   the store.
/// - `next` returns `Ok(None)` when the reader has returned every event that
///   the store holds now. It does not wait for new events. If the store
///   records more events after that, a later call returns them.
/// - After `next` returns an error, the reader stays at the same place. Thus
///   the next call tries to read the same event again. The same is true if
///   the caller drops the future of `next` before it completes.
/// - `acknowledge` saves the place after the last event that `next` returned,
///   under the name of the reader.
/// - `acknowledge` changes nothing if the reader has returned no event after
///   its last successful acknowledgment. Only a returned event gives the
///   reader a place to save.
/// - After `acknowledge` returns an error, the reader still has the place to
///   save. Thus a later call tries to save it again.
/// - `next` does not save a place. Thus a new reader with the same name
///   returns again each event that was not acknowledged.
///
/// [`Store`]: super::Store
/// [`Subscription::next`]: crate::Subscription::next
///
/// # Examples
///
/// This reader returns the events of a list that it owns. It saves no place,
/// so `acknowledge` does nothing.
///
/// ```
/// use std::collections::VecDeque;
///
/// use async_trait::async_trait;
/// use evan::{AcknowledgeEventsError, ReadEventError, Reader, RecordedEvent};
///
/// #[derive(Debug)]
/// struct Queue {
///     events: VecDeque<RecordedEvent>,
/// }
///
/// #[async_trait]
/// impl Reader for Queue {
///     async fn next(&mut self) -> Result<Option<RecordedEvent>, ReadEventError> {
///         Ok(self.events.pop_front())
///     }
///
///     async fn acknowledge(&mut self) -> Result<(), AcknowledgeEventsError> {
///         Ok(())
///     }
/// }
/// ```
#[async_trait]
pub trait Reader: Debug + Send + Sync {
    /// Returns the next event of the store, or `None` when no event is left
    ///
    /// # Errors
    ///
    /// Returns [`ReadEventError::StoreUnavailable`] if the store cannot be
    /// reached now. Returns [`ReadEventError::StoreFailed`] for each other
    /// fault. Put the cause in the `source` of the error.
    async fn next(&mut self) -> Result<Option<RecordedEvent>, ReadEventError>;

    /// Saves the place after the last event that `next` returned
    ///
    /// # Errors
    ///
    /// Returns [`AcknowledgeEventsError::StoreUnavailable`] if the store
    /// cannot be reached now. Returns [`AcknowledgeEventsError::StoreFailed`]
    /// for each other fault. Put the cause in the `source` of the error.
    async fn acknowledge(&mut self) -> Result<(), AcknowledgeEventsError>;
}
