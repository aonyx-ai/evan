//! The databases of the tests
//!
//! Each test gets a new database with the tables of the log. The server
//! comes from `DATABASE_URL`, whose user must be allowed to create
//! databases.

#![allow(
    clippy::missing_panics_doc,
    reason = "A helper of a test panics by design."
)]

use evan::{Event, Kind, Query, QueryItem, Tag};
use laravel::config::database::{ConnectionConfig, Database};
use laravel::db::{AssertSqlSafe, Connection, DatabaseManager};
use uuid::Uuid;

use crate::create_tables;

/// A database of one test
///
/// The manager owns the pools of the connections, so it stays alive as long
/// as the test uses the connection.
#[derive(Debug)]
pub(crate) struct TestDatabase {
    /// The manager of the connections of the test
    _manager: DatabaseManager,

    /// The connection to the database of the test
    connection: Connection,
}

impl TestDatabase {
    /// Returns a new database with the tables of the log
    pub(crate) async fn new() -> Self {
        let url = std::env::var("DATABASE_URL")
            .expect("`DATABASE_URL` should point to a server for the tests");
        let manager = DatabaseManager::new(&Database::default(), ".");
        let name = format!("evan_laravel_{}", Uuid::new_v4().simple());
        let server = manager
            .connect(ConnectionConfig::new(url.clone()))
            .expect("the server should accept the configuration");
        server
            .query(AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .unprepared()
            .await
            .expect("the server should create the database of the test");

        let (base, _) = url
            .rsplit_once('/')
            .expect("`DATABASE_URL` should end with the name of a database");
        let connection = manager
            .connect(ConnectionConfig::new(format!("{base}/{name}")))
            .expect("the database of the test should accept the configuration");
        let mut transaction = connection
            .begin()
            .await
            .expect("the transaction should begin");
        create_tables(&mut transaction)
            .await
            .expect("the tables should be created");
        transaction
            .commit()
            .await
            .expect("the tables should commit");

        Self {
            _manager: manager,
            connection,
        }
    }

    /// Returns the connection to the database of the test
    pub(crate) fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Returns the number of events in the log
    pub(crate) async fn count_events(&self) -> i64 {
        self.connection
            .query("SELECT COUNT(*) FROM evan_events")
            .scalar::<i64>()
            .await
            .expect("the log should be counted")
            .unwrap_or(0)
    }
}

/// Returns an event with a kind and tags
pub(crate) fn event(kind: &str, tags: &[&str]) -> Event {
    Event::builder()
        .kind(kind)
        .tags(tags.iter().map(|tag| Tag::new(*tag)))
        .payload(b"{}")
        .build()
}

/// Returns a query that selects the events with a kind and tags
pub(crate) fn query(kind: &str, tags: &[&str]) -> Query {
    Query::any_of([QueryItem::builder()
        .kinds([Kind::new(kind)])
        .tags(tags.iter().map(|tag| Tag::new(*tag)))
        .build()])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::TestDatabase;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<TestDatabase>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<TestDatabase>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<TestDatabase>();
    }
}
