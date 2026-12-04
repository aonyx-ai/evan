#![cfg_attr(not(doctest), doc = include_str!("../README.md"))]

mod event;
#[cfg(test)]
mod executor;
mod log;
pub mod memory;
mod query;
mod store;
mod subscription;

pub use self::event::{Event, EventId, Kind, ParseEventIdError, Payload, Tag};
pub use self::log::Log;
pub use self::query::Query;
pub use self::store::{AcknowledgeEventsError, AppendEventError, ReadEventError, Reader, Store};
pub use self::subscription::{Subscription, SubscriptionName};
