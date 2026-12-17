#![doc = include_str!("../README.md")]

mod condition;
mod create_tables;
mod database;
mod event_row;
mod find;
mod guard;
#[cfg(test)]
mod join;
mod lock;
mod migrate;
pub mod one_statement;
mod reader;
mod store;
mod timestamp;
pub mod timings;
mod transactional_append;
mod transactional_selection;
mod transactional_subscription;

pub use self::create_tables::{CreateTablesError, create_tables};
pub use self::find::find_on_connection;
pub use self::migrate::{MigrateSchemaError, migrate};
pub use self::store::Store;
pub use self::transactional_append::{
    ConditionalAppendOutcome, append_in_transaction, append_in_transaction_unless_selected,
};
pub use self::transactional_selection::{TransactionalSelection, select_in_transaction};
pub use self::transactional_subscription::{AdvanceSubscriptionError, TransactionalSubscription};
