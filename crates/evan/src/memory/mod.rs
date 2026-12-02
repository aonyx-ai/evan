//! An event log that keeps its events in the memory of the process
//!
//! This module holds a log for tests, for prototypes, and for applications
//! that do not need to keep their events after the process stops. A
//! [`Log`] records events, and a [`Subscription`] returns them in the order
//! of recording. The log keeps no event on a disk, so all events are lost
//! when the process stops.
//!
//! The functions that append and read events are asynchronous, but this log
//! does not wait for input or output. Each function locks a mutex for a short
//! time. Thus a call can block its thread for a moment while another thread
//! holds the mutex.
//!
//! # Examples
//!
//! ```
//! use evan::Event;
//! use evan::memory::Log;
//!
//! # async fn example() {
//! let log = Log::new();
//! log.append(Event::builder().kind("account.opened").payload(b"{}").build())
//!     .await;
//!
//! let mut subscription = log.subscribe();
//! let event = subscription.next().await;
//!
//! assert_eq!(
//!     event.map(|event| event.kind().get().to_owned()),
//!     Some("account.opened".to_owned())
//! );
//! # }
//! ```

#[cfg(test)]
mod executor;
mod log;
mod subscription;

pub use self::log::Log;
pub use self::subscription::Subscription;
