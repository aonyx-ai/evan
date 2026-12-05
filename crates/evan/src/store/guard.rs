//! The part of a store that guards an append with a selection

use std::fmt::Debug;

use async_trait::async_trait;

use super::AppendEventError;
use crate::{AppendOutcome, Event};

/// The part of a [`Store`] that records an event only if a selection is
/// still complete
///
/// A crate that implements [`Store`] also implements `Guard`. An application
/// does not call a guard. It calls [`Selection::append`], and the selection
/// calls its guard.
///
/// [`Store::select`] creates a guard together with the events that it
/// returns. The guard holds the query of that call and the place in the
/// store where the read ended. The place is private to the guard and its
/// store, as the place of a [`Reader`] is. Thus no other code sees this
/// place.
///
/// # Contract
///
/// - `append` checks the events that the store recorded after the place of
///   the guard. If the query selects none of them, `append` records the
///   event at the end of the store and returns [`AppendOutcome::Recorded`].
/// - If the query selects one of them, `append` records nothing and returns
///   [`AppendOutcome::SelectionOutdated`].
/// - The check and the record are one step. No other append to the store
///   can record an event between them.
/// - If the store already holds an event with the id of the new event,
///   `append` records nothing and returns [`AppendOutcome::Recorded`]. This
///   rule comes before the check of the selection. Thus a second append of
///   an event that the first one recorded returns `Recorded`, also when the
///   selection is outdated now.
/// - `append` does not move the place of the guard.
///
/// [`Reader`]: super::Reader
/// [`Selection`]: crate::Selection
/// [`Selection::append`]: crate::Selection::append
/// [`Store`]: super::Store
/// [`Store::select`]: super::Store::select
///
/// # Examples
///
/// This guard never finds a newer event, so it always reports that the store
/// contains the event. A test can use such a guard to build a
/// [`Selection`] without a store.
///
/// ```
/// use async_trait::async_trait;
/// use evan::{AppendEventError, AppendOutcome, Event, Guard, Selection};
///
/// #[derive(Debug)]
/// struct Open;
///
/// #[async_trait]
/// impl Guard for Open {
///     async fn append(&self, _event: Event) -> Result<AppendOutcome, AppendEventError> {
///         Ok(AppendOutcome::Recorded)
///     }
/// }
///
/// let selection = Selection::builder().events(Vec::new()).guard(Open).build();
///
/// assert!(selection.events().is_empty());
/// ```
#[async_trait]
pub trait Guard: Debug + Send + Sync {
    /// Records an event at the end of the store if the selection of the
    /// guard is still complete
    ///
    /// # Errors
    ///
    /// Returns [`AppendEventError::StoreUnavailable`] if the store cannot be
    /// reached now. Returns [`AppendEventError::StoreFailed`] for each other
    /// fault. Put the cause in the `source` of the error. An outdated
    /// selection is not an error.
    async fn append(&self, event: Event) -> Result<AppendOutcome, AppendEventError>;
}
