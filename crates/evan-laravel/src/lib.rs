#![doc = include_str!("../README.md")]

mod condition;
mod create_tables;
mod database;
mod event_row;
mod find;
mod guard;
mod lock;
mod reader;
mod statement;
mod store;
#[cfg(test)]
mod testing;
mod transactional_append;
mod transactional_selection;
mod transactional_subscription;

pub use self::create_tables::{CreateTablesError, create_tables};
pub use self::find::find_in_transaction;
pub use self::store::Store;
pub use self::transactional_append::{
    ConditionalAppendOutcome, append_in_transaction, append_in_transaction_unless_selected,
};
pub use self::transactional_selection::{TransactionalSelection, select_in_transaction};
pub use self::transactional_subscription::{AdvanceSubscriptionError, TransactionalSubscription};
