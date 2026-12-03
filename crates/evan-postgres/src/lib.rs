#![cfg_attr(not(doctest), doc = include_str!("../README.md"))]

mod database;
#[cfg(test)]
mod join;
mod lock;
mod migrate;
mod reader;
mod store;

pub use self::migrate::{MigrateSchemaError, migrate};
pub use self::store::Store;
