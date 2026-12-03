//! The handle of an event log in PostgreSQL

mod append_event_error;

use evan::Event;
use sqlx::PgPool;

pub use self::append_event_error::AppendEventError;
use crate::Subscription;
use crate::lock;
use crate::store_fault::StoreFault;

/// The statement that records an event at the end of the table of events
const INSERT_EVENT: &str = "INSERT INTO evan_events (kind, payload) VALUES ($1, $2)";

/// An event log that keeps its events in a PostgreSQL database
///
/// The log records each event at the end of the log. The order of the log is
/// the order of recording. Each subscription returns the events in this one
/// order, also when several processes append to the same database at the
/// same time.
///
/// A `Log` is a handle around a pool of connections. A clone is cheap, and
/// each clone refers to the same events. Two logs that use the same database
/// also refer to the same events, because the database holds the events and
/// not the handle.
///
/// The log does not create its table. Call [`migrate`] one time before the
/// first append or read.
///
/// [`migrate`]: crate::migrate()
///
/// # Examples
///
/// ```
/// use evan::Event;
/// use evan_postgres::{Log, migrate};
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// migrate(&pool).await?;
/// let log = Log::new(pool);
/// let writer = log.clone();
///
/// writer
///     .append(Event::builder().kind("account.opened").payload(b"{}").build())
///     .await?;
///
/// let mut subscription = log.subscribe();
///
/// assert!(subscription.next().await?.is_some());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct Log {
    /// The pool of connections to the database that holds the events
    pool: PgPool,
}

impl Log {
    /// Creates a handle of the log in the database of a pool
    ///
    /// The function does not connect to the database and does not change it.
    /// The application chooses the runtime, the TLS, and the size of the
    /// pool.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan_postgres::Log;
    ///
    /// # async fn example(pool: sqlx::PgPool) {
    /// let log = Log::new(pool);
    /// # }
    /// ```
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Records an event at the end of the log
    ///
    /// The function opens a transaction and takes an advisory lock of the
    /// log. Then it inserts the event and commits. The lock makes appends
    /// wait for each other, so only one append records an event at a time.
    ///
    /// After this function returns `Ok`, each subscription of the log can
    /// return the event. This includes a subscription that existed before the
    /// call.
    ///
    /// # Errors
    ///
    /// Returns an [`AppendEventError`] if the database cannot be reached, if
    /// the schema does not exist, or if the database rejects a statement.
    ///
    /// PostgreSQL does not accept the NUL character in text. Thus the database
    /// rejects an event whose kind contains this character.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Event;
    /// use evan_postgres::Log;
    ///
    /// # async fn example(log: Log) -> Result<(), Box<dyn std::error::Error>> {
    /// let event = Event::builder().kind("account.opened").payload(b"{}").build();
    ///
    /// log.append(event).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn append(&self, event: Event) -> Result<(), AppendEventError> {
        self.record(&event)
            .await
            .map_err(StoreFault::classify)
            .map_err(AppendEventError::from_fault)
    }

    /// Returns a subscription that starts at the beginning of the log
    ///
    /// The subscription returns every event of the log, also the events that
    /// were recorded before this call. Each subscription keeps its own place in
    /// the log, so two subscriptions do not change each other. The function
    /// does not connect to the database.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan_postgres::Log;
    ///
    /// # async fn example(log: Log) -> Result<(), Box<dyn std::error::Error>> {
    /// let mut subscription = log.subscribe();
    ///
    /// while let Some(event) = subscription.next().await? {
    ///     assert!(!event.kind().get().is_empty());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn subscribe(&self) -> Subscription {
        Subscription::new(self.pool.clone())
    }

    /// Inserts an event in a transaction that holds the lock of the log
    ///
    /// # Errors
    ///
    /// Returns the error of the driver if a statement fails. The transaction
    /// is then dropped, and the database rolls it back. The position that the
    /// insert took stays unused.
    async fn record(&self, event: &Event) -> Result<(), sqlx::Error> {
        let mut transaction = self.pool.begin().await?;

        lock::acquire(&mut transaction).await?;
        sqlx::query(INSERT_EVENT)
            .bind(event.kind().get())
            .bind(event.payload().get())
            .execute(&mut *transaction)
            .await?;

        transaction.commit().await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::cell::Cell;

    use evan::Event;
    use sqlx::PgPool;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

    use super::{AppendEventError, INSERT_EVENT, Log};
    use crate::join::{TestFuture, join, join_all};
    use crate::{Subscription, lock, migrate};

    /// The number of connections that append at the same time
    const APPENDERS: usize = 8;

    /// The number of events that each connection appends
    const EVENTS_PER_APPENDER: usize = 50;

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn variant(error: &AppendEventError) -> &'static str {
        match error {
            AppendEventError::StoreUnavailable { .. } => "store unavailable",
            AppendEventError::SchemaMissing { .. } => "schema missing",
            AppendEventError::StatementRejected { .. } => "statement rejected",
            AppendEventError::StoreFailed { .. } => "store failed",
        }
    }

    async fn migrated_log(pool: PgPool) -> Log {
        migrate(&pool).await.expect("migrate should succeed");

        Log::new(pool)
    }

    async fn log_with_connections(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) -> Log {
        let connections = u32::try_from(APPENDERS + 2).expect("the count should fit");
        let pool = pool_options
            .max_connections(connections)
            .connect_with(connect_options)
            .await
            .expect("the pool should connect");

        migrated_log(pool).await
    }

    fn kinds_by_appender() -> Vec<Vec<String>> {
        (0..APPENDERS)
            .map(|appender| {
                (0..EVENTS_PER_APPENDER)
                    .map(|index| format!("appender-{appender}.event-{index:03}"))
                    .collect()
            })
            .collect()
    }

    async fn append_all(log: &Log, kinds: Vec<String>) {
        for kind in kinds {
            log.append(event(&kind))
                .await
                .expect("append should succeed");
        }
    }

    async fn append_from_several_connections(log: &Log) {
        let appenders: Vec<TestFuture<'_, ()>> = kinds_by_appender()
            .into_iter()
            .map(|kinds| -> TestFuture<'_, ()> { Box::pin(append_all(log, kinds)) })
            .collect();

        join_all(appenders).await;
    }

    async fn remaining_kinds(subscription: &mut Subscription) -> Vec<String> {
        let mut kinds = Vec::new();

        while let Some(event) = subscription.next().await.expect("next should succeed") {
            kinds.push(event.kind().get().to_owned());
        }

        kinds
    }

    async fn kinds_while_appending(
        subscription: &mut Subscription,
        appending: &Cell<bool>,
    ) -> Vec<String> {
        let mut kinds = Vec::new();

        while appending.get() {
            kinds.extend(remaining_kinds(subscription).await);
        }
        kinds.extend(remaining_kinds(subscription).await);

        kinds
    }

    async fn pause(pool: &PgPool) {
        sqlx::query("SELECT pg_sleep(0.5)")
            .execute(pool)
            .await
            .expect("the pause should succeed");
    }

    fn kinds_of_appender(kinds: &[String], appender: usize) -> Vec<String> {
        let prefix = format!("appender-{appender}.");

        kinds
            .iter()
            .filter(|kind| kind.starts_with(&prefix))
            .cloned()
            .collect()
    }

    #[sqlx::test(migrations = false)]
    async fn append_from_several_connections_keeps_the_order_of_each_appender(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let log = log_with_connections(pool_options, connect_options).await;

        append_from_several_connections(&log).await;
        let kinds = remaining_kinds(&mut log.subscribe()).await;
        let kinds: Vec<Vec<String>> = (0..APPENDERS)
            .map(|appender| kinds_of_appender(&kinds, appender))
            .collect();

        assert_eq!(kinds, kinds_by_appender());
    }

    #[sqlx::test(migrations = false)]
    async fn append_from_several_connections_records_every_event(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let log = log_with_connections(pool_options, connect_options).await;
        let mut expected = kinds_by_appender().concat();
        expected.sort();

        append_from_several_connections(&log).await;
        let mut kinds = remaining_kinds(&mut log.subscribe()).await;
        kinds.sort();

        assert_eq!(kinds, expected);
    }

    #[sqlx::test(migrations = false)]
    async fn append_records_an_equal_event(pool: PgPool) {
        let log = migrated_log(pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .payload(br#"{"owner":"Ada"}"#)
            .build();

        log.append(event.clone())
            .await
            .expect("append should succeed");
        let next = log.subscribe().next().await.expect("next should succeed");

        assert_eq!(next, Some(event));
    }

    #[sqlx::test(migrations = false)]
    async fn append_while_a_subscription_reads_gives_it_the_order_of_a_later_subscription(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let log = log_with_connections(pool_options, connect_options).await;
        let mut reader = log.subscribe();
        let appending = Cell::new(true);

        let ((), during) = join(
            async {
                append_from_several_connections(&log).await;
                appending.set(false);
            },
            kinds_while_appending(&mut reader, &appending),
        )
        .await;
        let after = remaining_kinds(&mut log.subscribe()).await;

        assert_eq!(during, after);
    }

    #[sqlx::test(migrations = false)]
    async fn append_while_an_earlier_append_is_open_gives_a_reader_the_order_of_a_later_subscription(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let log = log_with_connections(pool_options, connect_options).await;
        let mut reader = log.subscribe();
        let mut earlier = log
            .pool
            .begin()
            .await
            .expect("the transaction should begin");
        lock::acquire(&mut earlier)
            .await
            .expect("the lock should be taken");
        sqlx::query(INSERT_EVENT)
            .bind("account.opened")
            .bind(Vec::<u8>::new())
            .execute(&mut *earlier)
            .await
            .expect("the insert should succeed");

        let (append, mut during) = join(log.append(event("account.closed")), async {
            pause(&log.pool).await;
            let during = remaining_kinds(&mut reader).await;
            earlier.commit().await.expect("the commit should succeed");
            during
        })
        .await;
        append.expect("append should succeed");
        during.extend(remaining_kinds(&mut reader).await);
        let after = remaining_kinds(&mut log.subscribe()).await;

        assert_eq!(during, after);
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_binary_payload_records_the_same_bytes(pool: PgPool) {
        let log = migrated_log(pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .payload(vec![0xff, 0x00, 0x80, 0xc3])
            .build();

        log.append(event.clone())
            .await
            .expect("append should succeed");
        let next = log.subscribe().next().await.expect("next should succeed");

        assert_eq!(
            next.map(|event| event.payload().clone()),
            Some(event.payload().clone())
        );
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_nul_in_kind_returns_statement_rejected(pool: PgPool) {
        let log = migrated_log(pool).await;

        let error = log
            .append(event("account\0opened"))
            .await
            .expect_err("append should fail");

        assert_eq!(variant(&error), "statement rejected");
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_rejected_insert_returns_statement_rejected(pool: PgPool) {
        sqlx::query(
            "CREATE TABLE evan_events (position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
             kind TEXT NOT NULL CHECK (kind <> 'account.opened'), payload BYTEA NOT NULL)",
        )
        .execute(&pool)
        .await
        .expect("the table should be created");
        let log = Log::new(pool);

        let error = log
            .append(event("account.opened"))
            .await
            .expect_err("append should fail");

        assert_eq!(variant(&error), "statement rejected");
    }

    #[sqlx::test(migrations = false)]
    async fn append_without_schema_returns_schema_missing(pool: PgPool) {
        let log = Log::new(pool);

        let error = log
            .append(event("account.opened"))
            .await
            .expect_err("append should fail");

        assert_eq!(variant(&error), "schema missing");
    }

    #[sqlx::test(migrations = false)]
    async fn clone_refers_to_the_same_events(pool: PgPool) {
        let log = migrated_log(pool).await;
        let clone = log.clone();

        clone
            .append(event("account.opened"))
            .await
            .expect("append should succeed");
        let next = log.subscribe().next().await.expect("next should succeed");

        assert_eq!(next, Some(event("account.opened")));
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Log>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Log>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Log>();
    }
}
