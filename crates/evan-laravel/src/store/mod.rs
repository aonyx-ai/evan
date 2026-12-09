//! The store of the log on a connection of Laravel

use async_trait::async_trait;
use evan::{
    AppendEventError, Event, EventId, FindEventError, Query, RecordedEvent, SelectEventsError,
    Selection, SubscriptionName, Tag,
};
use laravel::Result;
use laravel::db::{Connection, Transaction};
use uuid::Uuid;

use crate::database;
use crate::find;
use crate::guard;
use crate::lock;
use crate::reader::Reader;
use crate::statement::Statement;

/// A store of the log in the PostgreSQL database of a Laravel connection
///
/// Give the store to [`evan::Log::new`]. The log then has the same
/// functions as a log in memory: `append`, `find`, `select`, and
/// `subscribe`. The store keeps the events in the table `evan_events`, and
/// the places of the subscriptions in `evan_subscriptions`. Create the
/// tables with [`create_tables`] before you use the store.
///
/// Each append runs in a transaction of the store, and the store commits it.
/// Laravel begins that transaction as a savepoint when the task already has
/// a transaction open on the same connection. The event then commits or
/// rolls back with that outer transaction. To make this explicit, give the
/// transaction to [`append_in_transaction`] instead.
///
/// Each read goes to the writer of the connection, also when the connection
/// has read replicas. A replica can lag behind the writer, and the log must
/// not return an old state.
///
/// The connection must use PostgreSQL. With a different driver, each
/// statement fails, and each function returns an error of the store.
///
/// [`append_in_transaction`]: crate::append_in_transaction()
/// [`create_tables`]: crate::create_tables()
///
/// # Examples
///
/// ```no_run
/// use evan::{Event, Log};
/// use evan_laravel::Store;
/// use laravel::db::Connection;
///
/// async fn record(connection: Connection) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
///     let log = Log::new(Store::new(connection));
///     let opened = Event::builder()
///         .kind("account.opened")
///         .payload(br#"{"owner":"Ada"}"#)
///         .build();
///     log.append(opened).await?;
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Store {
    /// The connection to the database of the log
    connection: Connection,
}

impl Store {
    /// Returns a store on a connection of Laravel
    ///
    /// The function does not connect to the database. The first statement
    /// of the store opens the pool of the connection.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use evan_laravel::Store;
    ///
    /// fn store() -> laravel::Result<Store> {
    ///     Ok(Store::new(laravel::db::default_connection()?))
    /// }
    /// ```
    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }

    /// Records an event in a transaction of the store
    ///
    /// # Errors
    ///
    /// Returns the error of the database if a statement fails.
    async fn record(&self, event: &Event) -> Result<()> {
        let mut transaction = self.connection.begin().await?;
        record_under_lock(&mut transaction, event).await?;

        transaction.commit().await
    }
}

/// Inserts an event under the lock of the log, in a transaction
///
/// The insert does nothing if the log already holds an event with the same
/// id. Thus an application can repeat an append after an error.
///
/// # Errors
///
/// Returns the error of the database if a statement fails.
pub(crate) async fn record_under_lock(
    transaction: &mut Transaction<'_>,
    event: &Event,
) -> Result<()> {
    lock::acquire(transaction).await?;
    insert_event(event)
        .in_transaction(transaction)
        .statement()
        .await?;

    Ok(())
}

/// Returns the statement that inserts an event
fn insert_event(event: &Event) -> Statement {
    let mut statement =
        Statement::new("INSERT INTO evan_events (id, kind, tags, payload, metadata) VALUES (");
    statement
        .push_bind(Uuid::from_bytes(event.id().to_bytes()))
        .push(", ")
        .push_bind(event.kind().get().to_owned())
        .push(", ")
        .push_text_array(event.tags().iter().map(Tag::get))
        .push(", ")
        .push_bind(event.payload().get().to_vec())
        .push(", ")
        .push_bind(event.metadata().get().to_vec())
        .push(") ON CONFLICT (id) DO NOTHING");

    statement
}

#[async_trait]
impl evan::Store for Store {
    async fn append(&self, event: Event) -> Result<(), AppendEventError> {
        self.record(&event).await.map_err(database::append_error)
    }

    async fn find(&self, id: EventId) -> Result<Option<RecordedEvent>, FindEventError> {
        find::find(&self.connection, id)
            .await
            .map_err(database::find_error)
    }

    fn reader(&self, name: SubscriptionName) -> Box<dyn evan::Reader> {
        Box::new(
            Reader::builder()
                .connection(self.connection.clone())
                .name(name)
                .build(),
        )
    }

    async fn select(&self, query: &Query) -> Result<Selection, SelectEventsError> {
        guard::select(&self.connection, query)
            .await
            .map_err(database::select_error)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{AppendEventError, AppendOutcome, EventId, Log};
    use laravel::config::database::{ConnectionConfig, Database};
    use laravel::db::DatabaseManager;

    use super::Store;
    use crate::testing::{TestDatabase, event, query};

    fn log(database: &TestDatabase) -> Log {
        Log::new(Store::new(database.connection().clone()))
    }

    #[tokio::test]
    async fn append_with_known_id_records_one_event() {
        let database = TestDatabase::new().await;
        let log = log(&database);
        let opened = event("account.opened", &[]);
        log.append(opened.clone())
            .await
            .expect("the first append should succeed");

        log.append(opened)
            .await
            .expect("the second append should succeed");

        assert_eq!(database.count_events().await, 1);
    }

    #[tokio::test]
    async fn append_with_unreachable_server_returns_store_unavailable() {
        let manager = DatabaseManager::new(&Database::default(), ".");
        let connection = manager
            .connect(ConnectionConfig::new(
                "postgres://postgres@127.0.0.1:1/postgres",
            ))
            .expect("the configuration should be accepted");
        let log = Log::new(Store::new(connection));

        let error = log
            .append(event("account.opened", &[]))
            .await
            .expect_err("the append should fail");

        assert!(matches!(error, AppendEventError::StoreUnavailable { .. }));
    }

    #[tokio::test]
    async fn find_after_append_returns_the_event() {
        let database = TestDatabase::new().await;
        let log = log(&database);
        let opened = evan::Event::builder()
            .kind("account.opened")
            .tags([
                evan::Tag::new("account:1"),
                evan::Tag::new("owner:'Ada', \"Lovelace\""),
            ])
            .payload(br#"{"owner":"Ada"}"#)
            .metadata(b"trace")
            .build();
        log.append(opened.clone())
            .await
            .expect("the append should succeed");

        let found = log
            .find(opened.id())
            .await
            .expect("the search should succeed")
            .expect("the log should hold the event");

        assert_eq!(found.into_event(), opened);
    }

    #[tokio::test]
    async fn find_after_append_returns_the_time_of_recording() {
        let database = TestDatabase::new().await;
        let log = log(&database);
        let opened = event("account.opened", &[]);
        log.append(opened.clone())
            .await
            .expect("the append should succeed");

        let found = log
            .find(opened.id())
            .await
            .expect("the search should succeed")
            .expect("the log should hold the event");

        #[expect(deprecated, reason = "The type of the time is not stable yet.")]
        let recorded_at = found.recorded_at();
        assert!(recorded_at.is_some());
    }

    #[tokio::test]
    async fn find_with_unknown_id_returns_none() {
        let database = TestDatabase::new().await;

        let found = log(&database)
            .find(EventId::random())
            .await
            .expect("the search should succeed");

        assert_eq!(found, None);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Store>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Store>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Store>();
    }

    #[tokio::test]
    async fn select_returns_the_selected_events() {
        let database = TestDatabase::new().await;
        let log = log(&database);
        for (kind, tag) in [
            ("account.opened", "account:1"),
            ("account.opened", "account:2"),
            ("account.closed", "account:1"),
        ] {
            log.append(event(kind, &[tag]))
                .await
                .expect("the append should succeed");
        }

        let selection = log
            .select(&query("account.opened", &["account:1"]))
            .await
            .expect("the selection should succeed");

        assert_eq!(selection.events().len(), 1);
    }

    #[tokio::test]
    async fn select_with_item_without_kinds_returns_no_events() {
        let database = TestDatabase::new().await;
        let log = log(&database);
        log.append(event("account.opened", &[]))
            .await
            .expect("the append should succeed");
        let any_kind = evan::Query::any_of([evan::QueryItem::builder().kinds([]).build()]);

        let selection = log
            .select(&any_kind)
            .await
            .expect("the selection should succeed");

        assert!(selection.events().is_empty());
    }

    #[tokio::test]
    async fn selection_append_after_selected_event_returns_selection_outdated() {
        let database = TestDatabase::new().await;
        let log = log(&database);
        let claim = query("username.claimed", &["username:ada"]);
        let selection = log
            .select(&claim)
            .await
            .expect("the selection should succeed");
        log.append(event("username.claimed", &["username:ada"]))
            .await
            .expect("the append should succeed");

        let outcome = selection
            .append(event("username.claimed", &["username:ada"]))
            .await
            .expect("the guarded append should succeed");

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[tokio::test]
    async fn selection_append_after_unselected_event_returns_recorded() {
        let database = TestDatabase::new().await;
        let log = log(&database);
        log.append(event("username.claimed", &["username:bob"]))
            .await
            .expect("the append should succeed");
        let claim = query("username.claimed", &["username:ada"]);
        let selection = log
            .select(&claim)
            .await
            .expect("the selection should succeed");
        log.append(event("username.claimed", &["username:eve"]))
            .await
            .expect("the append should succeed");

        let outcome = selection
            .append(event("username.claimed", &["username:ada"]))
            .await
            .expect("the guarded append should succeed");

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[tokio::test]
    async fn subscribe_after_acknowledge_continues_after_the_saved_place() {
        let database = TestDatabase::new().await;
        let log = log(&database);
        let first = event("account.opened", &[]);
        let second = event("account.closed", &[]);
        for event in [first, second.clone()] {
            log.append(event).await.expect("the append should succeed");
        }
        let mut subscription = log.subscribe("billing");
        subscription.next().await.expect("the read should succeed");
        subscription
            .acknowledge()
            .await
            .expect("the acknowledgement should succeed");

        let next = log
            .subscribe("billing")
            .next()
            .await
            .expect("the read should succeed")
            .expect("the log should hold a second event");

        assert_eq!(next.into_event(), second);
    }

    #[tokio::test]
    async fn subscribe_without_acknowledge_starts_at_the_first_event() {
        let database = TestDatabase::new().await;
        let log = log(&database);
        let first = event("account.opened", &[]);
        for event in [first.clone(), event("account.closed", &[])] {
            log.append(event).await.expect("the append should succeed");
        }
        log.subscribe("billing")
            .next()
            .await
            .expect("the read should succeed");

        let next = log
            .subscribe("billing")
            .next()
            .await
            .expect("the read should succeed")
            .expect("the log should hold an event");

        assert_eq!(next.into_event(), first);
    }
}
