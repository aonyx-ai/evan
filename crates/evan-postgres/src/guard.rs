//! The selection of events from PostgreSQL, and the guard of its append
//!
//! A selection reads the events that a query selects, and it remembers a
//! position. The guard later records an event only if the table holds no
//! selected event after that position. Both parts depend on the lock of the
//! log, which makes a position visible only after each lower position.
//! Thus an event that is recorded after the read has a higher position than
//! each event that the read saw.

use async_trait::async_trait;
use bon::Builder;
use evan::{AppendEventError, AppendOutcome, Event, Kind, Query, Selection, Tag};
use indoc::indoc;
use sqlx::types::Uuid;
use sqlx::{PgConnection, PgPool};

use crate::database;
use crate::event_row::EventRow;
use crate::lock;

/// The position before the first event of the table
///
/// Positions start at 1. Thus a check after this position reads the full
/// table.
pub(crate) const BEFORE_FIRST_EVENT: i64 = 0;

/// The statement that reads the highest position of the table of events
///
/// Positions start at 1, so the value 0 is before the first event.
const SELECT_LAST_POSITION: &str = indoc! {"
    SELECT COALESCE(MAX(position), 0)
    FROM evan_events
"};

/// The statement that reads each event that has one of the given kinds and
/// each of the given tags
const SELECT_EVENTS: &str = indoc! {"
    SELECT position, id, kind, tags, payload
    FROM evan_events
    WHERE kind = ANY($1) AND tags @> $2
    ORDER BY position
"};

/// The statement that opens the transaction of a guarded append
///
/// The check of the guard must see each event that was committed before the
/// transaction got the lock of the log. With `READ COMMITTED`, each
/// statement sees the data that is committed when the statement starts. A
/// stricter level sees the data from the start of the transaction, which is
/// before the wait for the lock. Thus the statement sets the level, and the
/// default of the database has no effect.
const BEGIN_READ_COMMITTED: &str = "BEGIN ISOLATION LEVEL READ COMMITTED";

/// The statement that records an event if the table holds no selected event
/// after a position
///
/// If the table already holds an event with the same id, the statement
/// records nothing. If the table holds no selected event, such an attempt
/// still takes a position, which stays unused.
const INSERT_EVENT_UNLESS_SELECTED: &str = indoc! {"
    INSERT INTO evan_events (id, kind, tags, payload)
    SELECT $1, $2, $3, $4
    WHERE NOT EXISTS (
        SELECT 1
        FROM evan_events
        WHERE position > $5 AND kind = ANY($6) AND tags @> $7
    )
    ON CONFLICT (id) DO NOTHING
"};

/// The statement that tells if the table holds an event with an id
const SELECT_EVENT_EXISTS: &str = indoc! {"
    SELECT EXISTS (
        SELECT 1
        FROM evan_events
        WHERE id = $1
    )
"};

/// The guard of a [`Store`], which records an event only if its selection is
/// still complete
///
/// A guard holds the query of its selection and the position where the read
/// of the selection ended. Each append takes a connection from the pool. The
/// guard holds no connection between two calls.
///
/// [`Store`]: crate::Store
#[derive(Debug, Builder)]
pub(crate) struct Guard {
    /// The pool of connections to the database that holds the events
    pool: PgPool,

    /// The query that selected the events of the selection
    query: Query,

    /// The position where the read of the selection ended
    ///
    /// The read saw each selected event up to this position. An event that
    /// the table records after the read has a higher position.
    position: i64,
}

impl Guard {
    /// Records an event in a transaction of its own, unless the selection
    /// is outdated
    ///
    /// The transaction has the isolation level `READ COMMITTED`, which the
    /// check of the guard needs.
    ///
    /// # Errors
    ///
    /// Returns the error of the driver if a statement fails. The transaction
    /// is then dropped, and the database rolls it back.
    async fn record(&self, event: &Event) -> Result<AppendOutcome, sqlx::Error> {
        let mut transaction = self.pool.begin_with(BEGIN_READ_COMMITTED).await?;

        let outcome =
            record_unless_selected(&mut transaction, event, &self.query, self.position).await?;
        transaction.commit().await?;

        Ok(outcome)
    }
}

#[async_trait]
impl evan::Guard for Guard {
    async fn append(&self, event: Event) -> Result<AppendOutcome, AppendEventError> {
        self.record(&event).await.map_err(database::append_error)
    }
}

/// Returns the events that a query selects, with a guard for an append
///
/// The function reads the highest position of the table first, and the
/// selected events after that. The guard gets the higher value of that
/// position and the position of the last selected event. The first value
/// keeps the check of the guard short when the query selects no event or
/// only old events. The second value covers a selected event that was
/// recorded between the two statements.
///
/// # Errors
///
/// Returns the error of the driver if a statement fails.
pub(crate) async fn select(pool: &PgPool, query: &Query) -> Result<Selection, sqlx::Error> {
    let mut connection = pool.acquire().await?;

    let last_position = sqlx::query_scalar::<_, i64>(SELECT_LAST_POSITION)
        .fetch_one(&mut *connection)
        .await?;
    let rows = sqlx::query_as::<_, EventRow>(SELECT_EVENTS)
        .bind(kinds_of(query))
        .bind(tags_of(query))
        .fetch_all(&mut *connection)
        .await?;

    let mut position = last_position;
    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        let (selected_position, event) = row.into_position_and_event();
        position = position.max(selected_position);
        events.push(event);
    }

    let guard = Guard::builder()
        .pool(pool.clone())
        .query(query.clone())
        .position(position)
        .build();

    Ok(Selection::builder().events(events).guard(guard).build())
}

/// Takes the lock of the log and inserts an event, unless the table holds a
/// selected event after a position
///
/// The connection must have an open transaction with the isolation level
/// `READ COMMITTED`. The lock stops each other append until that transaction
/// ends. Thus no other transaction can record a selected event between the
/// check and the commit.
///
/// If the statement inserts no row, the function reads if the table holds
/// the id of the event. An event that the table already holds counts as
/// recorded, also when the table holds a selected event after the position.
///
/// # Errors
///
/// Returns the error of the driver if a statement fails.
pub(crate) async fn record_unless_selected(
    connection: &mut PgConnection,
    event: &Event,
    query: &Query,
    position: i64,
) -> Result<AppendOutcome, sqlx::Error> {
    let id = Uuid::from_bytes(event.id().to_bytes());
    let tags: Vec<&str> = event.tags().iter().map(Tag::get).collect();

    lock::acquire(connection).await?;
    let inserted = sqlx::query(INSERT_EVENT_UNLESS_SELECTED)
        .bind(id)
        .bind(event.kind().get())
        .bind(tags)
        .bind(event.payload().get())
        .bind(position)
        .bind(kinds_of(query))
        .bind(tags_of(query))
        .execute(&mut *connection)
        .await?
        .rows_affected();
    if inserted > 0 {
        return Ok(AppendOutcome::Recorded);
    }

    let exists = sqlx::query_scalar::<_, bool>(SELECT_EVENT_EXISTS)
        .bind(id)
        .fetch_one(connection)
        .await?;
    if exists {
        return Ok(AppendOutcome::Recorded);
    }

    Ok(AppendOutcome::SelectionOutdated)
}

/// Returns the kinds of a query as the texts that a statement binds
fn kinds_of(query: &Query) -> Vec<&str> {
    query.kinds().iter().map(Kind::get).collect()
}

/// Returns the tags of a query as the texts that a statement binds
fn tags_of(query: &Query) -> Vec<&str> {
    query.tags().iter().map(Tag::get).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{
        AppendEventError, AppendOutcome, Event, Kind, Log, Query, SelectEventsError, Selection, Tag,
    };
    use indoc::indoc;
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use sqlx::types::Uuid;
    use sqlx::{PgPool, Postgres, Transaction};

    use super::Guard;
    use crate::database;
    use crate::join::{TestFuture, join, join_all};
    use crate::{Store, lock, migrate};

    /// The number of connections that append through a selection at the same
    /// time
    const APPENDERS: usize = 8;

    fn tagged(kind: &str, tags: &[&str]) -> Event {
        Event::builder()
            .kind(kind)
            .tags(tags.iter().map(|tag| Tag::new(*tag)))
            .payload(Vec::new())
            .build()
    }

    fn registered() -> Event {
        tagged("user.registered", &["username:ada"])
    }

    fn renamed() -> Event {
        tagged("user.renamed", &["username:ada"])
    }

    fn query() -> Query {
        Query::builder()
            .kinds([Kind::new("user.registered"), Kind::new("user.renamed")])
            .tags([Tag::new("username:ada")])
            .build()
    }

    fn kinds(events: &[Event]) -> Vec<&str> {
        events.iter().map(|event| event.kind().get()).collect()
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

    fn select_variant(error: &SelectEventsError) -> &'static str {
        match error {
            SelectEventsError::StoreUnavailable { .. } => "store unavailable",
            SelectEventsError::StoreFailed { .. } => "store failed",
        }
    }

    fn select_sqlstate(error: &SelectEventsError) -> Option<String> {
        match error {
            SelectEventsError::StoreFailed { source } => database::sqlstate(source.as_ref()),
            SelectEventsError::StoreUnavailable { .. } => None,
        }
    }

    async fn migrated_log(pool: &PgPool) -> Log {
        migrate(pool).await.expect("migrate should succeed");

        Log::new(Store::new(pool.clone()))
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

    async fn append(log: &Log, event: Event) {
        log.append(event).await.expect("append should succeed");
    }

    async fn select(log: &Log) -> Selection {
        log.select(&query()).await.expect("select should succeed")
    }

    async fn append_through(selection: &Selection, event: Event) -> AppendOutcome {
        selection
            .append(event)
            .await
            .expect("append should succeed")
    }

    async fn recorded(log: &Log) -> Vec<Event> {
        let mut subscription = log.subscribe("reader");
        let mut events = Vec::new();

        while let Some(event) = subscription.next().await.expect("next should succeed") {
            events.push(event);
        }

        events
    }

    /// Opens a transaction that holds the lock of the log and an event that
    /// is not committed yet
    async fn open_append(pool: &PgPool, event: &Event) -> Transaction<'static, Postgres> {
        let mut transaction = pool.begin().await.expect("the transaction should begin");
        lock::acquire(&mut transaction)
            .await
            .expect("the lock should be taken");
        let tags: Vec<&str> = event.tags().iter().map(Tag::get).collect();
        sqlx::query(indoc! {"
            INSERT INTO evan_events (id, kind, tags, payload)
            VALUES ($1, $2, $3, $4)
        "})
        .bind(Uuid::from_bytes(event.id().to_bytes()))
        .bind(event.kind().get())
        .bind(tags)
        .bind(event.payload().get())
        .execute(&mut *transaction)
        .await
        .expect("the insert should succeed");

        transaction
    }

    async fn commit_after_pause(pool: &PgPool, transaction: Transaction<'static, Postgres>) {
        sqlx::query("SELECT pg_sleep(0.5)")
            .execute(pool)
            .await
            .expect("the pause should succeed");
        transaction
            .commit()
            .await
            .expect("the commit should succeed");
    }

    async fn hide_table(pool: &PgPool) {
        sqlx::query("ALTER TABLE evan_events RENAME TO evan_events_hidden")
            .execute(pool)
            .await
            .expect("the table should be renamed");
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_selected_event_records_nothing(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        append(&log, registered()).await;

        let _ = append_through(&selection, renamed()).await;
        let events = recorded(&log).await;

        assert_eq!(kinds(&events), ["user.registered"]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_selected_event_returns_selection_outdated(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        append(&log, registered()).await;

        let outcome = append_through(&selection, registered()).await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_an_event_of_a_different_kind_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        append(&log, tagged("user.deleted", &["username:ada"])).await;

        let outcome = append_through(&selection, registered()).await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_an_event_with_a_different_tag_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        append(&log, tagged("user.registered", &["username:grace"])).await;

        let outcome = append_through(&selection, registered()).await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_from_several_connections_at_the_same_time_records_one_event(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        let log = migrated_log(&pool).await;
        let mut selections = Vec::new();
        for _ in 0..APPENDERS {
            selections.push(select(&log).await);
        }

        let appends: Vec<TestFuture<'_, AppendOutcome>> = selections
            .iter()
            .map(|selection| -> TestFuture<'_, AppendOutcome> {
                Box::pin(append_through(selection, registered()))
            })
            .collect();
        let outcomes = join_all(appends).await;
        let recorded = outcomes
            .iter()
            .filter(|outcome| **outcome == AppendOutcome::Recorded)
            .count();

        assert_eq!(recorded, 1);
    }

    #[sqlx::test(migrations = false)]
    async fn append_from_two_selections_of_events_that_the_query_does_not_select_records_both(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let first = select(&log).await;
        let second = select(&log).await;

        let outcomes = [
            append_through(&first, tagged("user.deleted", &["username:ada"])).await,
            append_through(&second, tagged("user.deleted", &["username:ada"])).await,
        ];

        assert_eq!(outcomes, [AppendOutcome::Recorded; 2]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_of_a_second_event_after_its_own_selected_event_returns_selection_outdated(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        let _ = append_through(&selection, registered()).await;

        let outcome = append_through(&selection, registered()).await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_of_recorded_event_after_a_selected_event_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        let event = registered();
        let _ = append_through(&selection, event.clone()).await;
        append(&log, renamed()).await;

        let outcome = append_through(&selection, event).await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_of_recorded_event_records_nothing(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        let event = registered();
        let _ = append_through(&selection, event.clone()).await;

        let _ = append_through(&selection, event).await;
        let events = recorded(&log).await;

        assert_eq!(kinds(&events), ["user.registered"]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_records_an_equal_event_at_the_end_of_the_table(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let opened = tagged("account.opened", &[]);
        append(&log, opened.clone()).await;
        let selection = select(&log).await;
        let event = Event::builder()
            .kind("user.registered")
            .tags([Tag::new("username:ada"), Tag::new("user:1")])
            .payload(br#"{"name":"Ada"}"#)
            .build();

        let _ = append_through(&selection, event.clone()).await;
        let events = recorded(&log).await;

        assert_eq!(events, [opened, event]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_while_an_append_of_a_selected_event_is_open_returns_selection_outdated(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        let earlier = open_append(&pool, &registered()).await;

        let (outcome, ()) = join(
            append_through(&selection, registered()),
            commit_after_pause(&pool, earlier),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_closed_pool_returns_store_unavailable(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        pool.close().await;

        let error = selection
            .append(registered())
            .await
            .expect_err("append should fail");

        assert_eq!(variant(&error), "store unavailable");
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_selected_events_before_the_selection_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, registered()).await;
        let selection = select(&log).await;

        let outcome = append_through(&selection, renamed()).await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_serializable_as_the_default_level_sees_the_event_of_an_open_append(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let connect_options =
            connect_options.options([("default_transaction_isolation", "serializable")]);
        let pool = pool_with_connections(pool_options, connect_options).await;
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        let earlier = open_append(&pool, &registered()).await;

        let (outcome, ()) = join(
            append_through(&selection, registered()),
            commit_after_pause(&pool, earlier),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_without_table_returns_the_sqlstate_of_the_missing_table(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        hide_table(&pool).await;

        let error = selection
            .append(registered())
            .await
            .expect_err("append should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("42P01"));
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Guard>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Guard>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Guard>();
    }

    #[sqlx::test(migrations = false)]
    async fn select_returns_an_equal_event(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let event = Event::builder()
            .kind("user.registered")
            .tags([Tag::new("username:ada"), Tag::new("user:1")])
            .payload(br#"{"name":"Ada"}"#)
            .build();
        append(&log, event.clone()).await;

        let selection = select(&log).await;

        assert_eq!(selection.events(), &[event]);
    }

    #[sqlx::test(migrations = false)]
    async fn select_returns_the_selected_events_in_the_order_of_recording(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, registered()).await;
        append(&log, tagged("user.registered", &["username:grace"])).await;
        append(&log, tagged("user.renamed", &["username:ada", "user:1"])).await;
        append(&log, tagged("user.deleted", &["username:ada"])).await;

        let selection = select(&log).await;

        assert_eq!(
            kinds(selection.events()),
            ["user.registered", "user.renamed"]
        );
    }

    #[sqlx::test(migrations = false)]
    async fn select_with_an_empty_table_returns_no_events(pool: PgPool) {
        let log = migrated_log(&pool).await;

        let selection = select(&log).await;

        assert!(selection.events().is_empty());
    }

    #[sqlx::test(migrations = false)]
    async fn select_with_closed_pool_returns_store_unavailable(pool: PgPool) {
        let log = Log::new(Store::new(pool.clone()));
        pool.close().await;

        let error = log.select(&query()).await.expect_err("select should fail");

        assert_eq!(select_variant(&error), "store unavailable");
    }

    #[sqlx::test(migrations = false)]
    async fn select_without_schema_returns_the_sqlstate_of_the_missing_table(pool: PgPool) {
        let log = Log::new(Store::new(pool));

        let error = log.select(&query()).await.expect_err("select should fail");

        assert_eq!(select_sqlstate(&error).as_deref(), Some("42P01"));
    }
}
