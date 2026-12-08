//! A store that cannot be reached, for the tests of the crate

use std::io;

use async_trait::async_trait;

use super::{
    AcknowledgeEventsError, AppendEventError, FindEventError, Guard, ReadEventError, Reader,
    SelectEventsError, Store,
};
use crate::{AppendOutcome, Event, EventId, Query, RecordedEvent, Selection, SubscriptionName};

/// A store whose calls all fail, because it cannot be reached
///
/// The tests use it to show that a log, a subscription, and a selection
/// return the error of their store. The type is also its own reader and its
/// own guard.
#[derive(Debug)]
pub(crate) struct Offline;

#[async_trait]
impl Guard for Offline {
    async fn append(&self, _event: Event) -> Result<AppendOutcome, AppendEventError> {
        Err(AppendEventError::StoreUnavailable { source: refused() })
    }
}

#[async_trait]
impl Reader for Offline {
    async fn next(&mut self) -> Result<Option<RecordedEvent>, ReadEventError> {
        Err(ReadEventError::StoreUnavailable { source: refused() })
    }

    async fn acknowledge(&mut self) -> Result<(), AcknowledgeEventsError> {
        Err(AcknowledgeEventsError::StoreUnavailable { source: refused() })
    }
}

#[async_trait]
impl Store for Offline {
    async fn append(&self, _event: Event) -> Result<(), AppendEventError> {
        Err(AppendEventError::StoreUnavailable { source: refused() })
    }

    async fn find(&self, _id: EventId) -> Result<Option<RecordedEvent>, FindEventError> {
        Err(FindEventError::StoreUnavailable { source: refused() })
    }

    fn reader(&self, _name: SubscriptionName) -> Box<dyn Reader> {
        Box::new(Self)
    }

    async fn select(&self, _query: &Query) -> Result<Selection, SelectEventsError> {
        Err(SelectEventsError::StoreUnavailable { source: refused() })
    }
}

/// Returns the error of a refused connection
fn refused() -> Box<io::Error> {
    Box::new(io::Error::from(io::ErrorKind::ConnectionRefused))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Offline;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Offline>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Offline>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Offline>();
    }
}
