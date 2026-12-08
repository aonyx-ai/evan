//! A store that keeps its events in the memory of the process
//!
//! This module holds a [`Store`] for tests, for prototypes, and for
//! applications that do not need to keep their events after the process
//! stops. Give the store to [`Log::new`] to get a log. The store keeps no
//! event on a disk, so all events are lost when the process stops.
//!
//! The functions of a log are asynchronous, but this store does not wait for
//! input or output. Each call locks a mutex for a short time. Thus a call can
//! block its thread for a moment while another thread holds the mutex. A
//! selection reads each event of the store while it holds the mutex, so it
//! takes longer in a large log.
//!
//! [`Log::new`]: crate::Log::new
//!
//! # Examples
//!
//! ```
//! use evan::memory::Store;
//! use evan::{Event, Log};
//!
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! let log = Log::new(Store::new());
//! log.append(Event::builder().kind("account.opened").payload(b"{}").build())
//!     .await?;
//!
//! let mut subscription = log.subscribe("accounts");
//! let recorded = subscription.next().await?;
//!
//! assert_eq!(
//!     recorded.map(|recorded| recorded.event().kind().get().to_owned()),
//!     Some("account.opened".to_owned())
//! );
//! # Ok(())
//! # }
//! ```

mod guard;
mod reader;
mod store;

pub use self::store::Store;
