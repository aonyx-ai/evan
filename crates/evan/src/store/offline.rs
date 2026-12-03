//! A store that cannot be reached, for the tests of the crate

use std::io;

use async_trait::async_trait;

use super::{AcknowledgeEventsError, AppendEventError, ReadEventError, Reader, Store};
use crate::{Event, SubscriptionName};

/// A store whose calls all fail, because it cannot be reached
///
/// The tests use it to show that a log and a subscription return the error
/// of their store. The type is also its own reader.
#[derive(Debug)]
pub(crate) struct Offline;

#[async_trait]
impl Reader for Offline {
    async fn next(&mut self) -> Result<Option<Event>, ReadEventError> {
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

    fn reader(&self, _name: SubscriptionName) -> Box<dyn Reader> {
        Box::new(Self)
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
