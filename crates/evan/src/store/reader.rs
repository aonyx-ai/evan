//! The part of a store that returns its events to a subscription

use std::fmt::Debug;

use async_trait::async_trait;

use super::ReadEventError;
use crate::Event;

/// The part of a [`Store`] that returns its events one at a time
///
/// A crate that implements [`Store`] also implements `Reader`. An application
/// does not call a reader. It calls [`Subscription::next`], and the
/// subscription calls its reader.
///
/// A reader holds a place in the events of one store. The place is private to
/// the reader. Thus each store chooses how it finds the next event, and no
/// other code sees a position.
///
/// # Contract
///
/// - A new reader starts before the first event of the store.
/// - `next` returns each event one time, in the order of the store.
/// - `next` returns `Ok(None)` when the reader has returned every event that
///   the store holds now. It does not wait for new events. If the store
///   records more events after that, a later call returns them.
/// - After `next` returns an error, the reader stays at the same place. Thus
///   the next call tries to read the same event again.
///
/// [`Store`]: super::Store
/// [`Subscription::next`]: crate::Subscription::next
///
/// # Examples
///
/// This reader returns the events of a list that it owns.
///
/// ```
/// use std::collections::VecDeque;
///
/// use async_trait::async_trait;
/// use evan::{Event, ReadEventError, Reader};
///
/// #[derive(Debug)]
/// struct Queue {
///     events: VecDeque<Event>,
/// }
///
/// #[async_trait]
/// impl Reader for Queue {
///     async fn next(&mut self) -> Result<Option<Event>, ReadEventError> {
///         Ok(self.events.pop_front())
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
    async fn next(&mut self) -> Result<Option<Event>, ReadEventError>;
}
