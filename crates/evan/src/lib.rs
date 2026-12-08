#![doc = include_str!("../README.md")]

mod event;
#[cfg(test)]
mod executor;
mod log;
pub mod memory;
mod query;
mod selection;
mod store;
mod subscription;

pub use self::event::{
    Event, EventId, Kind, Metadata, ParseEventIdError, Payload, RecordedEvent, Tag,
};
pub use self::log::Log;
pub use self::query::{Query, QueryItem};
pub use self::selection::{AppendOutcome, Selection};
pub use self::store::{
    AcknowledgeEventsError, AppendEventError, FindEventError, Guard, ReadEventError, Reader,
    SelectEventsError, Store,
};
pub use self::subscription::{Subscription, SubscriptionName};
