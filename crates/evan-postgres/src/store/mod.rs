//! The store that keeps the events of a log in PostgreSQL

use async_trait::async_trait;
use evan::{
    AppendEventError, Event, EventId, FindEventError, Query, RecordedEvent, SelectEventsError,
    Selection, SubscriptionName, Tag,
};
use indoc::indoc;
use sqlx::types::Uuid;
use sqlx::{PgConnection, PgPool};

use crate::database;
use crate::find;
use crate::guard;
use crate::lock;
use crate::reader::Reader;

/// The statement that records an event at the end of the table of events
///
/// If the table already holds an event with the same id, the statement
/// records nothing. Such an attempt still takes a position, which stays
/// unused.
const INSERT_EVENT: &str = indoc! {"
    INSERT INTO evan_events (id, kind, tags, payload, metadata)
    VALUES ($1, $2, $3, $4, $5)
    ON CONFLICT (id) DO NOTHING
"};

/// A store that keeps the events of a log in a PostgreSQL database
///
/// Give the store to [`Log::new`] to get a log. The log then records each
/// event in the database, and each subscription returns the events in the one
/// order of recording. This is also true when several processes append to the
/// same database at the same time.
///
/// A `Store` is a handle around a pool of connections. A clone is cheap, and
/// it uses the same pool. Two stores with different pools hold the same
/// events if their connections find the same tables.
///
/// The store does not create its tables. Create them with [`migrate`] or
/// with [`create_tables`] before the first append or read.
///
/// The statements of the crate give the names of the tables without a
/// schema. Thus each connection must find the tables through its
/// `search_path`. This applies to the connections of the pool, and to each
/// connection that the application gives to a function of the crate.
///
/// The database keeps one place for each name of a subscription, and a
/// subscription saves its place with `acknowledge`. Thus a later
/// subscription with the same name continues at the saved place, also in a
/// different process.
///
/// # Appends
///
/// An append opens a transaction and takes an advisory lock of the log. Then
/// it inserts the event and commits. The lock makes appends wait for each
/// other, so only one append records an event at a time.
///
/// The lock keeps the order of the log. The table gives each event a
/// position from a sequence. Without the lock, two transactions can commit
/// in the opposite order of their positions. A reader can then move past the
/// lower position, and it never returns that event.
///
/// The lock is the transaction-level advisory lock with the single `bigint`
/// key `1702257006`. Do not use this key for an advisory lock of the
/// application in the same database.
///
/// The table has a unique constraint on the id of an event. If the table
/// already holds an event with the same id, the append records nothing and
/// returns `Ok`.
///
/// The database gives each event its time of recording, with the default of
/// the column `recorded_at`. The time is that of the clock of the database
/// at the insert. Thus it is before the commit, and it can differ from the
/// clock of the application.
///
/// The transaction of an append sets the isolation level `READ COMMITTED`
/// itself. Thus the default level of the database has no effect. An append
/// of a recorded event returns `Ok`, also when a different connection
/// commits that event at the same time.
///
/// PostgreSQL does not accept the NUL character in text. Thus an append fails
/// for an event whose kind or tag contains this character, with the SQLSTATE
/// code `22021`.
///
/// The table has an index on the kinds and an index on the tags, and an
/// index limits the size of its entries. A kind or a tag of 2,000 bytes or
/// less always fits. PostgreSQL can reject a longer one, and the append then
/// fails with the SQLSTATE code `54000`.
///
/// # Selections
///
/// [`Log::select`] does not take the lock of the log. Thus it does not wait
/// for an append, and no append waits for it. One statement reads the
/// selected events in the order of recording, so the result shows the log
/// as it was at one moment.
///
/// An append through the selection takes the same advisory lock as each
/// other append. In the same transaction, it records the event only if the
/// log recorded no selected event after [`Log::select`] read the events.
///
/// The transaction of this append sets the isolation level `READ COMMITTED`
/// itself. Thus the check is correct with each default level of the
/// database.
///
/// # Searches
///
/// [`Log::find`] reads the event with an id in one statement, with the index
/// of the unique constraint on the id. It takes no lock that stops an
/// append, and it opens no transaction.
///
/// # Errors
///
/// Each function of the log, of its subscriptions, and of its selections
/// returns the `StoreUnavailable` variant of its error if the database
/// cannot be reached. This includes a pool that is closed, and a pool that
/// gives no connection before its timeout. Each function returns the
/// `StoreFailed` variant for each other fault.
///
/// The source is the error of `sqlx`, a `sqlx::Error`. If PostgreSQL
/// rejected a statement, this error has the SQLSTATE code of the server.
///
/// [`Log::find`]: evan::Log::find
/// [`Log::new`]: evan::Log::new
/// [`Log::select`]: evan::Log::select
/// [`create_tables`]: crate::create_tables()
/// [`migrate`]: crate::migrate()
///
/// # Examples
///
/// ```
/// use evan::{Event, Log};
/// use evan_postgres::{Store, migrate};
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// migrate(&pool).await?;
/// let log = Log::new(Store::new(pool));
///
/// log.append(Event::builder().kind("account.opened").payload(b"{}").build())
///     .await?;
///
/// let mut subscription = log.subscribe("accounts");
///
/// assert!(subscription.next().await?.is_some());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct Store {
    /// The pool of connections to the database that holds the events
    pool: PgPool,
}

impl Store {
    /// Creates a handle of the store in the database of a pool
    ///
    /// The function does not connect to the database and does not change it.
    /// The application chooses the runtime, the TLS, and the size of the
    /// pool.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Log;
    /// use evan_postgres::Store;
    ///
    /// # async fn example(pool: sqlx::PgPool) {
    /// let log = Log::new(Store::new(pool));
    /// # }
    /// ```
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Records an event in a transaction of its own
    ///
    /// The transaction has the isolation level `READ COMMITTED`. At a
    /// stricter level, the insert does not see an event with the same id
    /// that was committed during the wait for the lock. PostgreSQL then
    /// rejects the insert, and the append of a recorded event fails.
    ///
    /// # Errors
    ///
    /// Returns the error of the driver if a statement fails. The transaction
    /// is then dropped, and the database rolls it back. The position that the
    /// insert took stays unused.
    async fn record(&self, event: &Event) -> Result<(), sqlx::Error> {
        let mut transaction = self.pool.begin_with(lock::BEGIN_READ_COMMITTED).await?;

        record_under_lock(&mut transaction, event).await?;

        transaction.commit().await
    }
}

/// Takes the lock of the log and inserts an event on a connection
///
/// The connection must have an open transaction, because the lock ends with
/// its transaction. The caller commits the transaction.
///
/// # Errors
///
/// Returns the error of the driver if a statement fails.
pub(crate) async fn record_under_lock(
    connection: &mut PgConnection,
    event: &Event,
) -> Result<(), sqlx::Error> {
    let tags: Vec<&str> = event.tags().iter().map(Tag::get).collect();

    lock::acquire(connection).await?;
    sqlx::query(INSERT_EVENT)
        .bind(Uuid::from_bytes(event.id().to_bytes()))
        .bind(event.kind().get())
        .bind(tags)
        .bind(event.payload().get())
        .bind(event.metadata().get())
        .execute(connection)
        .await?;

    Ok(())
}

#[async_trait]
impl evan::Store for Store {
    async fn append(&self, event: Event) -> Result<(), AppendEventError> {
        self.record(&event).await.map_err(database::append_error)
    }

    /// Returns the event with an id, if the table of events holds it
    ///
    /// The function reads with one statement on a connection of the pool.
    async fn find(&self, id: EventId) -> Result<Option<RecordedEvent>, FindEventError> {
        find::find(&self.pool, id)
            .await
            .map_err(database::find_error)
    }

    /// Returns a reader that starts at the place saved under a name
    ///
    /// The function does not connect to the database. The reader reads its
    /// saved place in its first call to `next`.
    fn reader(&self, name: SubscriptionName) -> Box<dyn evan::Reader> {
        Box::new(Reader::builder().pool(self.pool.clone()).name(name).build())
    }

    /// Returns the events that a query selects, with a guard for an append
    ///
    /// The function reads the events with two statements on one connection
    /// of the pool, and it opens no transaction.
    async fn select(&self, query: &Query) -> Result<Selection, SelectEventsError> {
        guard::select(&self.pool, query)
            .await
            .map_err(database::select_error)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::cell::Cell;

    use evan::{AppendEventError, Event, Log, Metadata, RecordedEvent, Subscription, Tag};
    use indoc::indoc;
    use sqlx::PgPool;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use sqlx::types::Uuid;

    use super::{INSERT_EVENT, Store};
    use crate::database;
    use crate::join::{TestFuture, join, join_all};
    use crate::{lock, migrate};

    /// The number of connections that append at the same time
    const APPENDERS: usize = 8;

    /// The number of events that each connection appends
    const EVENTS_PER_APPENDER: usize = 50;

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn kind(recorded: Option<&RecordedEvent>) -> Option<&str> {
        recorded.map(|recorded| recorded.event().kind().get())
    }

    fn variant(error: &AppendEventError) -> &'static str {
        match error {
            AppendEventError::StoreUnavailable { .. } => "store unavailable",
            AppendEventError::StoreFailed { .. } => "store failed",
        }
    }

    fn sqlstate(error: &AppendEventError) -> Option<String> {
        match error {
            AppendEventError::StoreFailed { source } => database::sqlstate(source.as_ref()),
            AppendEventError::StoreUnavailable { .. } => None,
        }
    }

    async fn migrated_log(pool: PgPool) -> Log {
        migrate(&pool).await.expect("migrate should succeed");

        Log::new(Store::new(pool))
    }

    async fn pool_with_connections(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) -> PgPool {
        let connections = u32::try_from(APPENDERS + 2).expect("the count should fit");

        pool_options
            .max_connections(connections)
            .connect_with(connect_options)
            .await
            .expect("the pool should connect")
    }

    async fn log_with_connections(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) -> Log {
        migrated_log(pool_with_connections(pool_options, connect_options).await).await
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

        while let Some(recorded) = subscription.next().await.expect("next should succeed") {
            kinds.push(recorded.event().kind().get().to_owned());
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

    /// Returns a text of a given length that PostgreSQL cannot compress
    ///
    /// PostgreSQL compresses a long entry of an index before it checks the
    /// size. A text without a repeated part stays as long as it is.
    fn noise(length: usize) -> String {
        let mut state: u32 = 0x6576_616E;

        (0..length)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);

                char::from_digit(state >> 27, 32).unwrap_or('0')
            })
            .collect()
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
        let kinds = remaining_kinds(&mut log.subscribe("reader")).await;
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
        let mut kinds = remaining_kinds(&mut log.subscribe("reader")).await;
        kinds.sort();

        assert_eq!(kinds, expected);
    }

    #[sqlx::test(migrations = false)]
    #[expect(
        deprecated,
        reason = "The test reads the time, and the type of the time is not stable yet."
    )]
    async fn append_gives_the_event_the_time_of_the_append(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        let event = event("account.opened");
        let id = event.id();
        let before = database::clock(&pool)
            .await
            .expect("the database should return its time");

        log.append(event).await.expect("append should succeed");
        let after = database::clock(&pool)
            .await
            .expect("the database should return its time");
        let recorded_at = log
            .find(id)
            .await
            .expect("find should succeed")
            .and_then(|event| event.recorded_at());

        assert!(recorded_at.is_some_and(|time| (before..=after).contains(&time)));
    }

    #[sqlx::test(migrations = false)]
    async fn append_of_recorded_event_keeps_the_time_of_the_first_append(pool: PgPool) {
        let log = migrated_log(pool).await;
        let event = event("account.opened");
        let id = event.id();
        log.append(event.clone())
            .await
            .expect("append should succeed");
        let first = log.find(id).await.expect("find should succeed");

        log.append(event).await.expect("append should succeed");
        let second = log.find(id).await.expect("find should succeed");

        assert_eq!(second, first);
    }

    #[sqlx::test(migrations = false)]
    async fn append_of_recorded_event_records_nothing(pool: PgPool) {
        let log = migrated_log(pool).await;
        let event = event("account.opened");
        log.append(event.clone())
            .await
            .expect("append should succeed");

        log.append(event).await.expect("append should succeed");
        let kinds = remaining_kinds(&mut log.subscribe("reader")).await;

        assert_eq!(kinds, ["account.opened"]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_of_recorded_event_with_other_metadata_keeps_the_first_metadata(pool: PgPool) {
        let log = migrated_log(pool).await;
        let first = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .metadata(vec![0xff, 0x00, 0x80, 0xc3])
            .build();
        let id = first.id();
        let second = Event::builder()
            .id(id)
            .kind("account.opened")
            .payload(Vec::new())
            .metadata(b"other")
            .build();
        log.append(first).await.expect("append should succeed");

        log.append(second).await.expect("append should succeed");
        let found = log.find(id).await.expect("find should succeed");

        assert_eq!(
            found.map(|recorded| recorded.event().metadata().clone()),
            Some(Metadata::new([0xff, 0x00, 0x80, 0xc3]))
        );
    }

    #[sqlx::test(migrations = false)]
    async fn append_of_second_event_with_equal_kind_and_payload_records_both(pool: PgPool) {
        let log = migrated_log(pool).await;
        log.append(event("account.opened"))
            .await
            .expect("append should succeed");

        log.append(event("account.opened"))
            .await
            .expect("append should succeed");
        let kinds = remaining_kinds(&mut log.subscribe("reader")).await;

        assert_eq!(kinds, ["account.opened", "account.opened"]);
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
        let next = log
            .subscribe("reader")
            .next()
            .await
            .expect("next should succeed")
            .map(RecordedEvent::into_event);

        assert_eq!(next, Some(event));
    }

    #[sqlx::test(migrations = false)]
    async fn append_while_a_subscription_reads_gives_it_the_order_of_a_later_subscription(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let log = log_with_connections(pool_options, connect_options).await;
        let mut reader = log.subscribe("reader");
        let appending = Cell::new(true);

        let ((), during) = join(
            async {
                append_from_several_connections(&log).await;
                appending.set(false);
            },
            kinds_while_appending(&mut reader, &appending),
        )
        .await;
        let after = remaining_kinds(&mut log.subscribe("reader")).await;

        assert_eq!(during, after);
    }

    #[sqlx::test(migrations = false)]
    async fn append_while_an_earlier_append_is_open_gives_a_reader_the_order_of_a_later_subscription(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        let log = migrated_log(pool.clone()).await;
        let mut reader = log.subscribe("reader");
        let mut earlier = pool.begin().await.expect("the transaction should begin");
        lock::acquire(&mut earlier)
            .await
            .expect("the lock should be taken");
        let opened = event("account.opened");
        sqlx::query(INSERT_EVENT)
            .bind(Uuid::from_bytes(opened.id().to_bytes()))
            .bind(opened.kind().get())
            .bind(Vec::<String>::new())
            .bind(opened.payload().get())
            .bind(opened.metadata().get())
            .execute(&mut *earlier)
            .await
            .expect("the insert should succeed");

        let (append, mut during) = join(log.append(event("account.closed")), async {
            pause(&pool).await;
            let during = remaining_kinds(&mut reader).await;
            earlier.commit().await.expect("the commit should succeed");
            during
        })
        .await;
        append.expect("append should succeed");
        during.extend(remaining_kinds(&mut reader).await);
        let after = remaining_kinds(&mut log.subscribe("reader")).await;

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
        let next = log
            .subscribe("reader")
            .next()
            .await
            .expect("next should succeed");

        assert_eq!(
            next.map(|recorded| recorded.event().payload().clone()),
            Some(event.payload().clone())
        );
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_closed_pool_returns_store_unavailable(pool: PgPool) {
        let log = Log::new(Store::new(pool.clone()));
        pool.close().await;

        let error = log
            .append(event("account.opened"))
            .await
            .expect_err("append should fail");

        assert_eq!(variant(&error), "store unavailable");
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_kind_of_2000_bytes_records_the_event(pool: PgPool) {
        let log = migrated_log(pool).await;
        let kind = noise(2000);

        log.append(event(&kind))
            .await
            .expect("append should succeed");
        let kinds = remaining_kinds(&mut log.subscribe("reader")).await;

        assert_eq!(kinds, [kind]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_kind_of_3000_bytes_returns_the_sqlstate_of_the_rejection(pool: PgPool) {
        let log = migrated_log(pool).await;

        let error = log
            .append(event(&noise(3000)))
            .await
            .expect_err("append should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("54000"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_metadata_gives_a_subscription_the_same_bytes(pool: PgPool) {
        let log = migrated_log(pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .payload(Vec::new())
            .metadata(vec![0xff, 0x00, 0x80, 0xc3])
            .build();

        log.append(event).await.expect("append should succeed");
        let next = log
            .subscribe("reader")
            .next()
            .await
            .expect("next should succeed");

        assert_eq!(
            next.map(|recorded| recorded.event().metadata().clone()),
            Some(Metadata::new([0xff, 0x00, 0x80, 0xc3]))
        );
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_nul_in_kind_returns_the_sqlstate_of_the_rejection(pool: PgPool) {
        let log = migrated_log(pool).await;

        let error = log
            .append(event("account\0opened"))
            .await
            .expect_err("append should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("22021"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_nul_in_tag_returns_the_sqlstate_of_the_rejection(pool: PgPool) {
        let log = migrated_log(pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .tags([Tag::new("account:\0")])
            .payload(Vec::new())
            .build();

        let error = log.append(event).await.expect_err("append should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("22021"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_rejected_insert_returns_the_sqlstate_of_the_rejection(pool: PgPool) {
        sqlx::query(indoc! {"
            CREATE TABLE evan_events (
                position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
                id UUID NOT NULL UNIQUE,
                kind TEXT NOT NULL CHECK (kind <> 'account.opened'),
                tags TEXT[] NOT NULL,
                payload BYTEA NOT NULL,
                metadata BYTEA NOT NULL
            )
        "})
        .execute(&pool)
        .await
        .expect("the table should be created");
        let log = Log::new(Store::new(pool));

        let error = log
            .append(event("account.opened"))
            .await
            .expect_err("append should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("23514"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_serializable_as_the_default_level_of_the_event_of_an_open_append_succeeds(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let connect_options =
            connect_options.options([("default_transaction_isolation", "serializable")]);
        let pool = pool_with_connections(pool_options, connect_options).await;
        let log = migrated_log(pool.clone()).await;
        let opened = event("account.opened");
        let mut earlier = pool.begin().await.expect("the transaction should begin");
        lock::acquire(&mut earlier)
            .await
            .expect("the lock should be taken");
        sqlx::query(INSERT_EVENT)
            .bind(Uuid::from_bytes(opened.id().to_bytes()))
            .bind(opened.kind().get())
            .bind(Vec::<String>::new())
            .bind(opened.payload().get())
            .bind(opened.metadata().get())
            .execute(&mut *earlier)
            .await
            .expect("the insert should succeed");

        let (append, ()) = join(log.append(opened.clone()), async {
            pause(&pool).await;
            earlier.commit().await.expect("the commit should succeed");
        })
        .await;

        assert!(append.is_ok());
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_tag_of_2000_bytes_records_the_event(pool: PgPool) {
        let log = migrated_log(pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .tags([Tag::new(noise(2000))])
            .payload(Vec::new())
            .build();

        log.append(event.clone())
            .await
            .expect("append should succeed");
        let next = log
            .subscribe("reader")
            .next()
            .await
            .expect("next should succeed")
            .map(RecordedEvent::into_event);

        assert_eq!(next, Some(event));
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_tag_of_3000_bytes_returns_the_sqlstate_of_the_rejection(pool: PgPool) {
        let log = migrated_log(pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .tags([Tag::new(noise(3000))])
            .payload(Vec::new())
            .build();

        let error = log.append(event).await.expect_err("append should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("54000"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_tags_records_the_same_tags(pool: PgPool) {
        let log = migrated_log(pool).await;
        let event = Event::builder()
            .kind("account.opened")
            .tags([Tag::new("user:ada"), Tag::new("account:123")])
            .payload(Vec::new())
            .build();

        log.append(event.clone())
            .await
            .expect("append should succeed");
        let next = log
            .subscribe("reader")
            .next()
            .await
            .expect("next should succeed")
            .map(RecordedEvent::into_event);

        assert_eq!(next, Some(event));
    }

    #[sqlx::test(migrations = false)]
    async fn append_without_schema_returns_the_sqlstate_of_the_missing_table(pool: PgPool) {
        let log = Log::new(Store::new(pool));

        let error = log
            .append(event("account.opened"))
            .await
            .expect_err("append should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("42P01"));
    }

    #[sqlx::test(migrations = false)]
    async fn clone_refers_to_the_same_events(pool: PgPool) {
        migrate(&pool).await.expect("migrate should succeed");
        let store = Store::new(pool);
        let log = Log::new(store.clone());
        let clone = Log::new(store);

        clone
            .append(event("account.opened"))
            .await
            .expect("append should succeed");
        let next = log
            .subscribe("reader")
            .next()
            .await
            .expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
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
}
