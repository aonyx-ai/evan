//! The selection of events from PostgreSQL, and the guard of its append
//!
//! A selection reads the events that a query selects, and it remembers a
//! position. The guard later records an event only if the table holds no
//! selected event after that position. Both parts depend on the lock of the
//! log, which makes a position visible only after each lower position.
//! Thus an event that is recorded after the read has a higher position than
//! each event that the read saw.
//!
//! An event that the read saw stays in the table, with one exception. A
//! transaction of an application can read its own events before it commits
//! them. It can then roll back to a savepoint, and the newest of these
//! events are gone. The read ended at the newest event that it saw. Thus
//! the guard also records nothing if the table no longer holds the event at
//! the position.

use async_trait::async_trait;
use bon::Builder;
use evan::{AppendEventError, AppendOutcome, Event, Query, Selection, Tag};
use indoc::indoc;
use sqlx::types::Uuid;
use sqlx::{PgConnection, PgPool, Postgres, QueryBuilder};

use crate::condition;
use crate::database;
use crate::event_row::{EventRow, event_columns};
use crate::lock;
use crate::timestamp::Timestamp;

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

    /// PROTOTYPE: the rest of the end of the read
    end: SelectionEnd,
}

/// PROTOTYPE: where the read of a selection ended
///
/// With the guards `shared` and `tags`, the position of a selection is the
/// watermark, because an event with a lower position than the newest
/// visible event can still commit. The read also returns the selected events
/// after the watermark. The check of an append must not count them, so the
/// selection keeps their positions.
#[derive(Clone, Debug, Default)]
pub(crate) struct SelectionEnd {
    /// The positions of the selected events that the read saw after the
    /// position of the selection
    pub(crate) seen: Vec<i64>,

    /// The position of an event that the table must still hold, or the
    /// position before the first event
    pub(crate) anchor: i64,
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
        let mut laps = crate::timings::Laps::start();
        let mut transaction = self.pool.begin_with(lock::BEGIN_READ_COMMITTED).await?;
        laps.timings.begin = laps.lap();
        laps.timings.conditional = true;

        let outcome = record_unless_selected(
            &mut transaction,
            event,
            &self.query,
            self.position,
            &self.end,
            &mut laps,
        )
        .await?;
        transaction.commit().await?;
        laps.committed();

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
/// The function reads on a connection of the pool. The guard gets the
/// position where the read ended.
///
/// # Errors
///
/// Returns the error of the driver if a statement fails.
pub(crate) async fn select(pool: &PgPool, query: &Query) -> Result<Selection, sqlx::Error> {
    let mut connection = pool.acquire().await?;
    let (events, position, end) = read_selection(&mut connection, query).await?;

    let guard = Guard::builder()
        .pool(pool.clone())
        .query(query.clone())
        .position(position)
        .end(end)
        .build();

    Ok(Selection::builder().events(events).guard(guard).build())
}

/// Returns the events that a query selects, and the position where the read
/// ended
///
/// The function reads the highest position of the table first, and the
/// selected events after that. It returns the higher value of that position
/// and the position of the last selected event. The first value keeps the
/// check of an append short when the query selects no event or only old
/// events. The second value covers a selected event that was recorded
/// between the two statements.
///
/// The function reads on the given connection. In an open transaction, it
/// also returns the events that the transaction recorded.
///
/// # Errors
///
/// Returns the error of the driver if a statement fails.
pub(crate) async fn read_selection(
    connection: &mut PgConnection,
    query: &Query,
) -> Result<(Vec<Event>, i64, SelectionEnd), sqlx::Error> {
    let from_watermark = match lock::Mode::current() {
        lock::Mode::Log => false,
        lock::Mode::Shared | lock::Mode::Tags => true,
    };
    let statement = if from_watermark {
        crate::reader::SELECT_WATERMARK
    } else {
        SELECT_LAST_POSITION
    };
    let last_position = sqlx::query_scalar::<_, i64>(statement)
        .fetch_one(&mut *connection)
        .await?;
    let rows = select_events(query)
        .build_query_as::<EventRow>()
        .fetch_all(&mut *connection)
        .await?;

    let mut position = last_position;
    let mut end = SelectionEnd::default();
    let mut events = Vec::with_capacity(rows.len());
    for row in rows {
        let (selected_position, event) = row.into_position_and_event();
        if from_watermark {
            if selected_position > position {
                end.seen.push(selected_position);
            }
            end.anchor = selected_position;
        } else {
            position = position.max(selected_position);
        }
        events.push(event);
    }
    if !from_watermark {
        end.anchor = position;
    }

    Ok((events, position, end))
}

/// Takes the lock of the log and inserts an event, unless the table holds a
/// selected event after a position
///
/// The connection must have an open transaction with the isolation level
/// `READ COMMITTED`. The lock stops each other append until that transaction
/// ends. Thus no other transaction can record a selected event between the
/// check and the commit.
///
/// The function also inserts nothing if the table no longer holds the event
/// at the position. Then the transaction rolled back an event that the read
/// of the selection saw. The position before the first event has no event,
/// so this check does not apply to it.
///
/// If the statement inserts no row, the function reads if the table holds
/// the id of the event. An event that the table already holds counts as
/// recorded, also when the selection is outdated.
///
/// # Errors
///
/// Returns the error of the driver if a statement fails. Returns
/// [`sqlx::Error::Encode`] before any statement if the time of the event
/// does not fit into the format of PostgreSQL. A time that fits the format
/// can still be outside the range of dates of PostgreSQL. PostgreSQL then
/// rejects the insert with the SQLSTATE code `22008`, and it rejects each
/// later statement of the transaction until a rollback.
pub(crate) async fn record_unless_selected(
    connection: &mut PgConnection,
    event: &Event,
    query: &Query,
    position: i64,
    end: &SelectionEnd,
    laps: &mut crate::timings::Laps,
) -> Result<AppendOutcome, sqlx::Error> {
    let id = Uuid::from_bytes(event.id().to_bytes());
    let recorded_at = Timestamp::new(event.recorded_at())?;

    lock::acquire_for_condition(&mut *connection, query, event).await?;
    laps.locked();
    let inserted = insert_event_unless_selected(event, recorded_at, query, position, end)
        .build()
        .execute(&mut *connection)
        .await?
        .rows_affected();
    laps.timings.insert = laps.lap();
    if inserted > 0 {
        return Ok(AppendOutcome::Recorded);
    }

    let exists = sqlx::query_scalar::<_, bool>(SELECT_EVENT_EXISTS)
        .bind(id)
        .fetch_one(connection)
        .await?;
    laps.timings.exists = laps.lap();
    if exists {
        return Ok(AppendOutcome::Recorded);
    }

    Ok(AppendOutcome::SelectionOutdated)
}

/// Returns the statement that reads each event that a query selects, in the
/// order of the table
fn select_events(query: &Query) -> QueryBuilder<Postgres> {
    let mut statement = QueryBuilder::new(concat!(
        "SELECT ",
        event_columns!(),
        " FROM evan_events WHERE "
    ));
    condition::push_selected(&mut statement, query);
    statement.push(" ORDER BY position");

    statement
}

/// Returns the statement that records an event if the table holds no event
/// after a position that a query selects
///
/// The statement also records nothing if the table does not hold the event
/// at the position, unless the position is before the first event. A
/// rollback to a savepoint removes the newest events of a transaction. Thus
/// if the event at the position is there, each event that the read saw is
/// there.
///
/// If the table already holds an event with the same id, the statement
/// records nothing. If the table holds no selected event, such an attempt
/// still takes a position, which stays unused.
fn insert_event_unless_selected(
    event: &Event,
    recorded_at: Timestamp,
    query: &Query,
    position: i64,
    end: &SelectionEnd,
) -> QueryBuilder<Postgres> {
    let tags: Vec<&str> = event.tags().iter().map(Tag::get).collect();

    let mut statement = QueryBuilder::new(
        "INSERT INTO evan_events (id, kind, tags, payload, metadata, recorded_at) ",
    );
    statement
        .push("SELECT ")
        .push_bind(Uuid::from_bytes(event.id().to_bytes()))
        .push(", ")
        .push_bind(event.kind().get())
        .push(", ")
        .push_bind(tags)
        .push(", ")
        .push_bind(event.payload().get())
        .push(", ")
        .push_bind(event.metadata().get())
        .push(", ")
        .push_bind(recorded_at)
        .push(" WHERE NOT EXISTS (SELECT 1 FROM evan_events WHERE position > ")
        .push_bind(position)
        .push(" AND position <> ALL(")
        .push_bind(end.seen.clone())
        .push(") AND ");
    condition::push_selected(&mut statement, query);
    statement
        .push(") AND (")
        .push_bind(end.anchor)
        .push(" = ")
        .push_bind(BEFORE_FIRST_EVENT)
        .push(" OR EXISTS (SELECT 1 FROM evan_events WHERE position = ")
        .push_bind(end.anchor)
        .push(")) ON CONFLICT (id) DO NOTHING");

    statement
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::time::{Duration, SystemTime};

    use evan::{
        AppendEventError, AppendOutcome, Event, Kind, Log, Metadata, Query, QueryItem,
        SelectEventsError, Selection, Tag,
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
        Query::any_of([QueryItem::builder()
            .kinds([Kind::new("user.registered"), Kind::new("user.renamed")])
            .tags([Tag::new("username:ada")])
            .build()])
    }

    fn booked(tags: &[&str]) -> Event {
        tagged("seat.booked", tags)
    }

    fn released(tags: &[&str]) -> Event {
        tagged("seat.released", tags)
    }

    /// Returns a query with one item for each tag, which selects the events
    /// that book or release a seat with that tag
    fn booking_query(tags: &[&str]) -> Query {
        Query::any_of(tags.iter().map(|tag| {
            QueryItem::builder()
                .kinds([Kind::new("seat.booked"), Kind::new("seat.released")])
                .tags([Tag::new(*tag)])
                .build()
        }))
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

    async fn select_for_booking(log: &Log, tags: &[&str]) -> Selection {
        log.select(&booking_query(tags))
            .await
            .expect("select should succeed")
    }

    /// Selects for each booking first, and then appends the bookings at the
    /// same time
    async fn outcomes_of_bookings_at_the_same_time(
        log: &Log,
        bookings: &[[String; 2]],
    ) -> Vec<AppendOutcome> {
        let bookings: Vec<[&str; 2]> = bookings
            .iter()
            .map(|tags| tags.each_ref().map(String::as_str))
            .collect();
        let mut selections = Vec::new();
        for tags in &bookings {
            selections.push(select_for_booking(log, tags).await);
        }

        let appends: Vec<TestFuture<'_, AppendOutcome>> = selections
            .iter()
            .zip(&bookings)
            .map(|(selection, tags)| -> TestFuture<'_, AppendOutcome> {
                Box::pin(append_through(selection, booked(tags)))
            })
            .collect();

        join_all(appends).await
    }

    fn count_recorded(outcomes: &[AppendOutcome]) -> usize {
        outcomes
            .iter()
            .filter(|outcome| **outcome == AppendOutcome::Recorded)
            .count()
    }

    async fn append_through(selection: &Selection, event: Event) -> AppendOutcome {
        selection
            .append(event)
            .await
            .expect("append should succeed")
    }

    /// Returns the number of bookings that no later release ended
    fn open_bookings(events: &[Event]) -> usize {
        events.iter().fold(0, |open: usize, event| {
            if event.kind().get() == "seat.booked" {
                open + 1
            } else {
                open.saturating_sub(1)
            }
        })
    }

    /// Books a seat for a passenger if the selected events show that the seat
    /// is free and that the passenger has no seat
    ///
    /// The function returns `None` if the decision refuses the booking.
    async fn book_if_free(log: &Log, tags: &[&str]) -> Option<AppendOutcome> {
        let selection = select_for_booking(log, tags).await;
        if open_bookings(selection.events()) > 0 {
            return None;
        }

        Some(append_through(&selection, booked(tags)).await)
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
    async fn append_after_a_booking_for_the_same_passenger_returns_selection_outdated(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]).await;
        append(&log, booked(&["seat:14C", "passenger:ada"])).await;

        let outcome = append_through(&selection, booked(&["seat:12A", "passenger:ada"])).await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_booking_of_a_different_seat_for_a_different_passenger_returns_recorded(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]).await;
        append(&log, booked(&["seat:14C", "passenger:grace"])).await;

        let outcome = append_through(&selection, booked(&["seat:12A", "passenger:ada"])).await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_booking_of_the_same_seat_returns_selection_outdated(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]).await;
        append(&log, booked(&["seat:12A", "passenger:grace"])).await;

        let outcome = append_through(&selection, booked(&["seat:12A", "passenger:ada"])).await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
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

        assert_eq!(count_recorded(&outcomes), 1);
    }

    #[sqlx::test(migrations = false)]
    async fn append_from_several_connections_for_the_same_passenger_records_one_booking(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        let log = migrated_log(&pool).await;
        let bookings: Vec<[String; 2]> = (0..APPENDERS)
            .map(|seat| [format!("seat:{seat}A"), "passenger:ada".to_owned()])
            .collect();

        let outcomes = outcomes_of_bookings_at_the_same_time(&log, &bookings).await;

        assert_eq!(count_recorded(&outcomes), 1);
    }

    #[sqlx::test(migrations = false)]
    async fn append_from_several_connections_for_the_same_seat_records_one_booking(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        let log = migrated_log(&pool).await;
        let bookings: Vec<[String; 2]> = (0..APPENDERS)
            .map(|passenger| ["seat:12A".to_owned(), format!("passenger:{passenger}")])
            .collect();

        let outcomes = outcomes_of_bookings_at_the_same_time(&log, &bookings).await;

        assert_eq!(count_recorded(&outcomes), 1);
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
    async fn append_of_recorded_event_that_the_query_does_not_select_returns_recorded(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        let event = tagged("user.deleted", &["username:ada"]);
        let _ = append_through(&selection, event.clone()).await;

        let outcome = append_through(&selection, event).await;

        assert_eq!(outcome, AppendOutcome::Recorded);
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
    async fn append_with_a_query_without_items_after_an_event_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = log
            .select(&Query::any_of([]))
            .await
            .expect("select should succeed");
        append(&log, registered()).await;

        let outcome = append_through(&selection, registered()).await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    #[cfg_attr(windows, ignore = "the system time of Windows cannot hold this time")]
    async fn append_with_a_time_beyond_the_range_of_postgres_returns_store_failed(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        let event = Event::builder()
            .kind("user.registered")
            .payload(Vec::new())
            .recorded_at(SystemTime::UNIX_EPOCH + Duration::from_secs(u64::from(u32::MAX) << 24))
            .build();

        let error = selection
            .append(event)
            .await
            .expect_err("append should fail");

        assert_eq!(variant(&error), "store failed");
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
    async fn append_with_metadata_records_the_same_bytes(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let selection = select(&log).await;
        let event = Event::builder()
            .kind("user.registered")
            .payload(Vec::new())
            .metadata(vec![0xff, 0x00, 0x80, 0xc3])
            .build();
        let id = event.id();

        let _ = append_through(&selection, event).await;
        let found = log.find(id).await.expect("find should succeed");

        assert_eq!(
            found.map(|event| event.metadata().clone()),
            Some(Metadata::new([0xff, 0x00, 0x80, 0xc3]))
        );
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

    #[sqlx::test(migrations = false)]
    async fn book_if_free_after_the_release_of_the_seat_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:12A", "passenger:ada"])).await;
        append(&log, released(&["seat:12A", "passenger:ada"])).await;

        let outcome = book_if_free(&log, &["seat:12A", "passenger:grace"]).await;

        assert_eq!(outcome, Some(AppendOutcome::Recorded));
    }

    #[sqlx::test(migrations = false)]
    async fn book_if_free_for_a_passenger_with_a_seat_returns_none(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:14C", "passenger:grace"])).await;

        let outcome = book_if_free(&log, &["seat:12A", "passenger:grace"]).await;

        assert_eq!(outcome, None);
    }

    #[sqlx::test(migrations = false)]
    async fn book_if_free_with_an_occupied_seat_returns_none(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:12A", "passenger:ada"])).await;

        let outcome = book_if_free(&log, &["seat:12A", "passenger:grace"]).await;

        assert_eq!(outcome, None);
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
    async fn select_of_event_with_metadata_returns_the_same_bytes(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let event = Event::builder()
            .kind("user.registered")
            .tags([Tag::new("username:ada")])
            .payload(Vec::new())
            .metadata(vec![0xff, 0x00, 0x80, 0xc3])
            .build();
        append(&log, event).await;

        let selection = select(&log).await;

        assert_eq!(
            selection
                .events()
                .first()
                .map(|event| event.metadata().clone()),
            Some(Metadata::new([0xff, 0x00, 0x80, 0xc3]))
        );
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
    async fn select_with_an_event_that_two_items_select_returns_the_event_one_time(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:12A", "passenger:ada"])).await;

        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]).await;

        assert_eq!(selection.events().len(), 1);
    }

    #[sqlx::test(migrations = false)]
    async fn select_with_closed_pool_returns_store_unavailable(pool: PgPool) {
        let log = Log::new(Store::new(pool.clone()));
        pool.close().await;

        let error = log.select(&query()).await.expect_err("select should fail");

        assert_eq!(select_variant(&error), "store unavailable");
    }

    #[sqlx::test(migrations = false)]
    async fn select_with_two_items_returns_the_events_of_each_item_in_the_order_of_recording(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let of_the_seat = booked(&["seat:12A", "passenger:grace"]);
        let of_the_passenger = booked(&["seat:14C", "passenger:ada"]);
        append(&log, of_the_seat.clone()).await;
        append(&log, booked(&["seat:20F", "passenger:edsger"])).await;
        append(&log, of_the_passenger.clone()).await;

        let selection = select_for_booking(&log, &["seat:12A", "passenger:ada"]).await;

        assert_eq!(selection.events(), &[of_the_seat, of_the_passenger]);
    }

    #[sqlx::test(migrations = false)]
    async fn select_without_items_returns_no_events(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, registered()).await;

        let selection = log
            .select(&Query::any_of([]))
            .await
            .expect("select should succeed");

        assert!(selection.events().is_empty());
    }

    #[sqlx::test(migrations = false)]
    async fn select_without_schema_returns_the_sqlstate_of_the_missing_table(pool: PgPool) {
        let log = Log::new(Store::new(pool));

        let error = log.select(&query()).await.expect_err("select should fail");

        assert_eq!(select_sqlstate(&error).as_deref(), Some("42P01"));
    }
}
