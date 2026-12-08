//! The selection that an application reads and guards in a transaction of
//! its own
//!
//! A [`Selection`] of a [`Log`] reads its events on a connection of the
//! store, and its append commits a transaction of its own. The function and
//! the type of this module do the same work on a connection of the caller,
//! in the transaction that the caller opened. Thus the decision, its event,
//! and the other changes of the application are saved together, or not at
//! all.
//!
//! [`Log`]: evan::Log
//! [`Selection`]: evan::Selection

use evan::{AppendEventError, AppendOutcome, Event, Query, RecordedEvent, SelectEventsError};
use getset::Getters;
use sqlx::PgConnection;

use crate::database;
use crate::guard;
use crate::transactional_append::{require_read_committed, require_transaction};

/// The events that a query selects, as a transaction of the application read
/// them
///
/// [`select_in_transaction`] creates the selection. The application reads
/// its events to make a decision, such as "this seat is free". Then it
/// records the result with [`append`], on the connection of the same
/// transaction. The log records that event only if it recorded no other
/// selected event after the selection was read.
///
/// The selection is the [`Selection`] of a [`Log`] for a transaction of the
/// application. Use it when the decision must commit together with other
/// changes of the application, such as a row of a table. Without such
/// changes, [`Log::select`] is easier to use.
///
/// The selection holds no connection. It keeps the query and a place in the
/// log, which stay private. It does not change when the log records more
/// events. To get the newer events, select again.
///
/// A decision can depend on more than one rule. Give the query one item for
/// each rule, as the documentation of [`Query`] shows.
///
/// [`Log`]: evan::Log
/// [`Log::select`]: evan::Log::select
/// [`Selection`]: evan::Selection
/// [`append`]: TransactionalSelection::append
///
/// # Examples
///
/// The example books a seat for a passenger. The seat must be free, and the
/// passenger must have no seat. A selected event that is a booking breaks
/// one of the two rules, unless a later event released that seat. The
/// example first looks for its own booking, because an earlier attempt can
/// be the one that recorded it.
///
/// ```
/// use evan::{AppendOutcome, Event, Kind, Query, QueryItem, Tag};
/// use evan_postgres::select_in_transaction;
///
/// fn bookings(tag: Tag) -> QueryItem {
///     QueryItem::builder()
///         .kinds([Kind::new("seat.booked"), Kind::new("seat.released")])
///         .tags([tag])
///         .build()
/// }
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let seat = Tag::new("seat:12A");
/// let passenger = Tag::new("passenger:ada");
/// let query = Query::any_of([bookings(seat.clone()), bookings(passenger.clone())]);
/// let booked = Event::builder()
///     .kind("seat.booked")
///     .tags([seat, passenger])
///     .payload(b"{}")
///     .build();
///
/// let mut transaction = pool.begin().await?;
/// let selection = select_in_transaction(&mut transaction, &query).await?;
///
/// let mut open = 0;
/// for recorded in selection.events() {
///     open += if recorded.event().kind().get() == "seat.booked" { 1 } else { -1 };
/// }
/// let recorded_before = selection
///     .events()
///     .iter()
///     .any(|recorded| recorded.event().id() == booked.id());
/// if recorded_before || open > 0 {
///     transaction.rollback().await?;
///     return Ok(());
/// }
///
/// sqlx::query("INSERT INTO bookings (event_id) VALUES ($1) ON CONFLICT DO NOTHING")
///     .bind(sqlx::types::Uuid::from_bytes(booked.id().to_bytes()))
///     .execute(&mut *transaction)
///     .await?;
/// match selection.append(&mut transaction, booked).await? {
///     AppendOutcome::Recorded => transaction.commit().await?,
///     AppendOutcome::SelectionOutdated => transaction.rollback().await?,
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Getters)]
pub struct TransactionalSelection {
    /// The events that the query selects, in the order of recording
    #[getset(get = "pub")]
    events: Vec<RecordedEvent>,

    /// The query that selected the events
    query: Query,

    /// The position where the read of the selection ended
    ///
    /// An event that the log records after the read has a higher position.
    position: i64,
}

impl TransactionalSelection {
    /// Records an event in the transaction of the caller if the selection is
    /// still complete
    ///
    /// The function takes the lock of the log. Then it looks for a selected
    /// event that the log recorded after the selection was read. If the log
    /// holds one, the function records nothing and returns
    /// [`AppendOutcome::SelectionOutdated`]. If not, it records the event
    /// and returns [`AppendOutcome::Recorded`]. It does not commit.
    ///
    /// The lock stays from the check until the transaction ends. Thus no
    /// other append can record a selected event between the check and the
    /// commit. Two transactions can decide with the same events at the same
    /// time. The log then records the event of one, and it tells the other
    /// that its selection is outdated.
    ///
    /// The log keeps the event when the caller commits the transaction. The
    /// event is lost when the caller rolls the transaction back.
    ///
    /// # An Outdated Selection
    ///
    /// The application decided without the newer event. Thus the changes
    /// that the transaction made for the decision can be wrong. Roll the
    /// transaction back, and repeat it with a new selection.
    ///
    /// The check includes an event that the same transaction recorded after
    /// the selection was read. Thus a second append through one selection
    /// returns `SelectionOutdated` if the query selects the first event.
    ///
    /// A rollback to a savepoint can also make a selection outdated. It does
    /// so if it removed an event that the transaction recorded before the
    /// selection was read. The selection can contain that event, but the log
    /// does not hold it. The function does not examine if the query selects
    /// the removed event. A rollback that removes only events from after the
    /// read does not make the selection outdated.
    ///
    /// # An Event That the Log Already Holds
    ///
    /// If the log already holds an event with the same id, the function
    /// records nothing and returns [`AppendOutcome::Recorded`], also when
    /// the selection is outdated. Thus the application can repeat the
    /// transaction after an error with a clone of the same event. Build the
    /// event one time, before the first attempt.
    ///
    /// `Recorded` does not tell that this transaction recorded the event. An
    /// earlier attempt can be the one that did. A second attempt gets its
    /// own event in the new selection if the first attempt committed before
    /// the read. Thus look for the id of the event in the selection before
    /// you decide, as the example of [`TransactionalSelection`] does.
    ///
    /// The id makes only the append of the event safe to repeat. A second
    /// attempt also runs the other statements of the transaction again. It
    /// can commit them when the function returns `Recorded` for an event of
    /// the first attempt. Make these statements safe to repeat as well.
    ///
    /// # The Lock of the Log
    ///
    /// PostgreSQL holds the lock of the log until the transaction ends, and
    /// each other append to the log waits for that moment. Thus append as
    /// the last step of the transaction, and commit immediately after it.
    /// The rules for the lock in [`append_in_transaction`] also apply to
    /// this function.
    ///
    /// # Isolation Level
    ///
    /// The transaction must have the isolation level `READ COMMITTED`, which
    /// is the default of PostgreSQL. At a stricter level, the check does not
    /// see an event that a different transaction committed after this
    /// transaction started to read. The function reads the level before it
    /// takes the lock. For a different level, it returns an error and
    /// records nothing.
    ///
    /// # Errors
    ///
    /// Returns [`AppendEventError::StoreUnavailable`] if the database cannot
    /// be reached. Returns [`AppendEventError::StoreFailed`] for each other
    /// fault. The source is then the error of `sqlx`.
    ///
    /// Returns [`AppendEventError::StoreFailed`] also if the transaction has
    /// a different isolation level than `READ COMMITTED`. The source then
    /// states the level, and it is not an error of `sqlx`. The transaction
    /// stays usable.
    ///
    /// The connection must have an open transaction. The function first runs
    /// `LOCK TABLE evan_events IN ACCESS SHARE MODE`, which PostgreSQL
    /// accepts only in a transaction. Without one, PostgreSQL rejects this
    /// statement with the SQLSTATE code `25P01`. The function then records
    /// nothing.
    ///
    /// If PostgreSQL rejected a statement in a transaction, it rejects each
    /// later statement of that transaction. Roll the transaction back before
    /// you use the connection again.
    ///
    /// [`append_in_transaction`]: crate::append_in_transaction
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{AppendOutcome, Event, Kind, Query, QueryItem, Tag};
    /// use evan_postgres::select_in_transaction;
    ///
    /// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
    /// let username = Tag::new("username:ada");
    /// let query = Query::any_of([QueryItem::builder()
    ///     .kinds([Kind::new("username.claimed"), Kind::new("username.released")])
    ///     .tags([username.clone()])
    ///     .build()]);
    /// let claimed = Event::builder()
    ///     .kind("username.claimed")
    ///     .tags([username])
    ///     .payload(br#"{"user":123}"#)
    ///     .build();
    ///
    /// let mut transaction = pool.begin().await?;
    /// let selection = select_in_transaction(&mut transaction, &query).await?;
    /// let free = selection
    ///     .events()
    ///     .last()
    ///     .is_none_or(|recorded| recorded.event().kind().get() == "username.released");
    ///
    /// if free && selection.append(&mut transaction, claimed).await? == AppendOutcome::Recorded {
    ///     transaction.commit().await?;
    /// } else {
    ///     transaction.rollback().await?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn append(
        &self,
        connection: &mut PgConnection,
        event: Event,
    ) -> Result<AppendOutcome, AppendEventError> {
        require_transaction(connection)
            .await
            .map_err(database::append_error)?;
        require_read_committed(connection).await?;

        guard::record_unless_selected(connection, &event, &self.query, self.position)
            .await
            .map_err(database::append_error)
    }
}

/// Returns the events that a query selects, as the transaction of the caller
/// sees them now
///
/// The function reads on the given connection, and it takes no lock that
/// stops an append. The result contains the events that the query selects,
/// in the order of recording. It includes an event that the same
/// transaction recorded before the call, and no event of a transaction that
/// is not committed.
///
/// The transaction can roll back to a savepoint later, and remove an event
/// that it recorded before the call. The append of the selection then
/// records nothing, because the selection is outdated.
///
/// Use the result to make a decision that depends on these events. Then
/// record the result of the decision with
/// [`TransactionalSelection::append`], in the same transaction.
///
/// The function reads all selected events into memory. Thus give the query
/// the tags that keep the selection small.
///
/// Use the isolation level `READ COMMITTED`, which is the default of
/// PostgreSQL. The function does not check the level, but the append of the
/// selection returns an error for a different level.
///
/// # Errors
///
/// Returns [`SelectEventsError::StoreUnavailable`] if the database cannot be
/// reached. Returns [`SelectEventsError::StoreFailed`] for each other fault.
/// The source is the error of `sqlx`.
///
/// The connection must have an open transaction. The function first runs
/// `LOCK TABLE evan_events IN ACCESS SHARE MODE`, which PostgreSQL accepts
/// only in a transaction. Without one, PostgreSQL rejects this statement
/// with the SQLSTATE code `25P01`.
///
/// If PostgreSQL rejected a statement in a transaction, it rejects each
/// later statement of that transaction. Roll the transaction back before
/// you use the connection again.
///
/// # Examples
///
/// ```
/// use evan::{Kind, Query, QueryItem, Tag};
/// use evan_postgres::select_in_transaction;
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let query = Query::any_of([QueryItem::builder()
///     .kinds([Kind::new("account.opened"), Kind::new("account.closed")])
///     .tags([Tag::new("account:123")])
///     .build()]);
///
/// let mut transaction = pool.begin().await?;
/// let selection = select_in_transaction(&mut transaction, &query).await?;
/// let open = selection
///     .events()
///     .last()
///     .is_some_and(|recorded| recorded.event().kind().get() == "account.opened");
/// # Ok(())
/// # }
/// ```
pub async fn select_in_transaction(
    connection: &mut PgConnection,
    query: &Query,
) -> Result<TransactionalSelection, SelectEventsError> {
    let (events, position) = read(connection, query)
        .await
        .map_err(database::select_error)?;

    Ok(TransactionalSelection {
        events,
        query: query.clone(),
        position,
    })
}

/// Reads the selected events and the position of the selection in the open
/// transaction of a connection
///
/// # Errors
///
/// Returns the error of the driver if a statement fails. PostgreSQL rejects
/// the first statement if the connection has no open transaction.
async fn read(
    connection: &mut PgConnection,
    query: &Query,
) -> Result<(Vec<RecordedEvent>, i64), sqlx::Error> {
    require_transaction(connection).await?;

    guard::read_selection(connection, query).await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{
        AppendEventError, AppendOutcome, Event, Kind, Log, Query, QueryItem, RecordedEvent,
        SelectEventsError, Tag,
    };
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use sqlx::{PgPool, Postgres, Transaction};

    use super::{TransactionalSelection, select_in_transaction};
    use crate::database;
    use crate::join::{TestFuture, join_all};
    use crate::{Store, append_in_transaction, migrate};

    /// The number of transactions that book at the same time
    const APPENDERS: usize = 8;

    const BEGIN_REPEATABLE_READ: &str = "BEGIN ISOLATION LEVEL REPEATABLE READ";

    fn tagged(kind: &str, tags: &[&str]) -> Event {
        Event::builder()
            .kind(kind)
            .tags(tags.iter().map(|tag| Tag::new(*tag)))
            .payload(Vec::new())
            .build()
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

    fn sqlstate(error: &AppendEventError) -> Option<String> {
        match error {
            AppendEventError::StoreFailed { source } => database::sqlstate(source.as_ref()),
            AppendEventError::StoreUnavailable { .. } => None,
        }
    }

    fn select_sqlstate(error: &SelectEventsError) -> Option<String> {
        match error {
            SelectEventsError::StoreFailed { source } => database::sqlstate(source.as_ref()),
            SelectEventsError::StoreUnavailable { .. } => None,
        }
    }

    fn source_message(error: &AppendEventError) -> String {
        match error {
            AppendEventError::StoreFailed { source }
            | AppendEventError::StoreUnavailable { source } => source.to_string(),
        }
    }

    fn count_recorded(outcomes: &[AppendOutcome]) -> usize {
        outcomes
            .iter()
            .filter(|outcome| **outcome == AppendOutcome::Recorded)
            .count()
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

    async fn begin(pool: &PgPool) -> Transaction<'static, Postgres> {
        pool.begin().await.expect("the transaction should begin")
    }

    async fn append(log: &Log, event: Event) {
        log.append(event).await.expect("append should succeed");
    }

    async fn recorded(log: &Log) -> Vec<Event> {
        let mut subscription = log.subscribe("reader");
        let mut events = Vec::new();

        while let Some(recorded) = subscription.next().await.expect("next should succeed") {
            events.push(recorded.into_event());
        }

        events
    }

    async fn select_for_booking(
        transaction: &mut Transaction<'static, Postgres>,
        tags: &[&str],
    ) -> TransactionalSelection {
        select_in_transaction(transaction, &booking_query(tags))
            .await
            .expect("select_in_transaction should succeed")
    }

    async fn append_through(
        selection: &TransactionalSelection,
        transaction: &mut Transaction<'static, Postgres>,
        event: Event,
    ) -> AppendOutcome {
        selection
            .append(transaction, event)
            .await
            .expect("append should succeed")
    }

    async fn append_in(transaction: &mut Transaction<'static, Postgres>, event: Event) {
        append_in_transaction(transaction, event)
            .await
            .expect("append_in_transaction should succeed");
    }

    async fn savepoint(transaction: &mut Transaction<'static, Postgres>) {
        sqlx::query("SAVEPOINT attempt")
            .execute(&mut **transaction)
            .await
            .expect("the savepoint should be set");
    }

    async fn rollback_to_savepoint(transaction: &mut Transaction<'static, Postgres>) {
        sqlx::query("ROLLBACK TO SAVEPOINT attempt")
            .execute(&mut **transaction)
            .await
            .expect("the rollback to the savepoint should succeed");
    }

    /// Returns the number of bookings that no later release ended
    /// Returns the events that the application appended, without what the
    /// store added
    fn events_of(recorded: &[RecordedEvent]) -> Vec<Event> {
        recorded
            .iter()
            .map(|recorded| recorded.event().clone())
            .collect()
    }

    fn open_bookings(events: &[RecordedEvent]) -> usize {
        events.iter().fold(0, |open: usize, recorded| {
            if recorded.event().kind().get() == "seat.booked" {
                open + 1
            } else {
                open.saturating_sub(1)
            }
        })
    }

    /// Appends a booking through a selection, and commits the transaction if
    /// the log recorded the booking
    async fn book(
        selection: TransactionalSelection,
        mut transaction: Transaction<'static, Postgres>,
        event: Event,
    ) -> AppendOutcome {
        let outcome = append_through(&selection, &mut transaction, event).await;

        match outcome {
            AppendOutcome::Recorded => transaction
                .commit()
                .await
                .expect("the commit should succeed"),
            AppendOutcome::SelectionOutdated => transaction
                .rollback()
                .await
                .expect("the rollback should succeed"),
        }

        outcome
    }

    /// Books a seat for a passenger in a transaction of its own
    ///
    /// The function books only if the selected events show a free seat and a
    /// passenger without a seat. It returns `None` if the decision refuses
    /// the booking.
    async fn book_if_free(pool: &PgPool, tags: &[&str]) -> Option<AppendOutcome> {
        let mut transaction = begin(pool).await;
        let selection = select_for_booking(&mut transaction, tags).await;
        if open_bookings(selection.events()) > 0 {
            return None;
        }

        Some(book(selection, transaction, booked(tags)).await)
    }

    /// Selects for each booking in a transaction of its own first, and then
    /// appends the bookings at the same time
    async fn outcomes_of_bookings_at_the_same_time(
        pool: &PgPool,
        bookings: &[[String; 2]],
    ) -> Vec<AppendOutcome> {
        let mut appends: Vec<TestFuture<'_, AppendOutcome>> = Vec::new();
        for tags in bookings {
            let tags = tags.each_ref().map(String::as_str);
            let mut transaction = begin(pool).await;
            let selection = select_for_booking(&mut transaction, &tags).await;

            appends.push(Box::pin(book(selection, transaction, booked(&tags))));
        }

        join_all(appends).await
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_booking_for_the_same_passenger_returns_selection_outdated(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;
        append(&log, booked(&["seat:14C", "passenger:ada"])).await;

        let outcome = append_through(
            &selection,
            &mut transaction,
            booked(&["seat:12A", "passenger:ada"]),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_booking_of_a_different_seat_for_a_different_passenger_returns_recorded(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;
        append(&log, booked(&["seat:14C", "passenger:grace"])).await;

        let outcome = append_through(
            &selection,
            &mut transaction,
            booked(&["seat:12A", "passenger:ada"]),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_booking_of_the_same_seat_returns_selection_outdated(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;
        append(&log, booked(&["seat:12A", "passenger:grace"])).await;

        let outcome = append_through(
            &selection,
            &mut transaction,
            booked(&["seat:12A", "passenger:ada"]),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_rollback_of_a_selected_event_returns_selection_outdated(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:12A", "passenger:ada"])).await;
        let mut transaction = begin(&pool).await;
        savepoint(&mut transaction).await;
        append_in(&mut transaction, released(&["seat:12A", "passenger:ada"])).await;
        let selection =
            select_for_booking(&mut transaction, &["seat:12A", "passenger:grace"]).await;
        rollback_to_savepoint(&mut transaction).await;

        let outcome = append_through(
            &selection,
            &mut transaction,
            booked(&["seat:12A", "passenger:grace"]),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_rollback_of_an_event_after_the_read_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:12A", "passenger:ada"])).await;
        append(&log, released(&["seat:12A", "passenger:ada"])).await;
        let mut transaction = begin(&pool).await;
        let selection =
            select_for_booking(&mut transaction, &["seat:12A", "passenger:grace"]).await;
        savepoint(&mut transaction).await;
        append_in(&mut transaction, booked(&["seat:12A", "passenger:edsger"])).await;
        rollback_to_savepoint(&mut transaction).await;

        let outcome = append_through(
            &selection,
            &mut transaction,
            booked(&["seat:12A", "passenger:grace"]),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_rollback_of_an_event_before_the_read_that_the_query_does_not_select_returns_selection_outdated(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        savepoint(&mut transaction).await;
        append_in(&mut transaction, booked(&["seat:20F", "passenger:edsger"])).await;
        let selection =
            select_for_booking(&mut transaction, &["seat:12A", "passenger:grace"]).await;
        rollback_to_savepoint(&mut transaction).await;

        let outcome = append_through(
            &selection,
            &mut transaction,
            booked(&["seat:12A", "passenger:grace"]),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_after_a_selected_event_of_the_same_transaction_returns_selection_outdated(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;
        append_in_transaction(&mut transaction, booked(&["seat:12A", "passenger:grace"]))
            .await
            .expect("append_in_transaction should succeed");

        let outcome = append_through(
            &selection,
            &mut transaction,
            booked(&["seat:12A", "passenger:ada"]),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[sqlx::test(migrations = false)]
    async fn append_from_several_transactions_for_the_same_passenger_records_one_booking(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        migrated_log(&pool).await;
        let bookings: Vec<[String; 2]> = (0..APPENDERS)
            .map(|seat| [format!("seat:{seat}A"), "passenger:ada".to_owned()])
            .collect();

        let outcomes = outcomes_of_bookings_at_the_same_time(&pool, &bookings).await;

        assert_eq!(count_recorded(&outcomes), 1);
    }

    #[sqlx::test(migrations = false)]
    async fn append_from_several_transactions_for_the_same_seat_records_one_booking(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        migrated_log(&pool).await;
        let bookings: Vec<[String; 2]> = (0..APPENDERS)
            .map(|passenger| ["seat:12A".to_owned(), format!("passenger:{passenger}")])
            .collect();

        let outcomes = outcomes_of_bookings_at_the_same_time(&pool, &bookings).await;

        assert_eq!(count_recorded(&outcomes), 1);
    }

    #[sqlx::test(migrations = false)]
    async fn append_of_recorded_event_after_a_selected_event_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;
        let event = booked(&["seat:12A", "passenger:ada"]);
        append(&log, event.clone()).await;

        let outcome = append_through(&selection, &mut transaction, event).await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_outside_transaction_returns_the_sqlstate_of_the_rejection(pool: PgPool) {
        migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;
        transaction
            .commit()
            .await
            .expect("the commit should succeed");
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let error = selection
            .append(&mut connection, booked(&["seat:12A", "passenger:ada"]))
            .await
            .expect_err("append should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("25P01"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_commit_records_an_equal_event(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;
        let event = booked(&["seat:12A", "passenger:ada"]);

        let _ = book(selection, transaction, event.clone()).await;
        let events = recorded(&log).await;

        assert_eq!(events, [event]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_repeatable_read_leaves_the_transaction_usable(pool: PgPool) {
        migrated_log(&pool).await;
        let mut transaction = pool
            .begin_with(BEGIN_REPEATABLE_READ)
            .await
            .expect("the transaction should begin");
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;
        selection
            .append(&mut transaction, booked(&["seat:12A", "passenger:ada"]))
            .await
            .expect_err("append should fail");

        let one = sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&mut *transaction)
            .await
            .expect("the transaction should accept a statement");

        assert_eq!(one, 1);
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_repeatable_read_states_the_level_in_the_source(pool: PgPool) {
        migrated_log(&pool).await;
        let mut transaction = pool
            .begin_with(BEGIN_REPEATABLE_READ)
            .await
            .expect("the transaction should begin");
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;

        let error = selection
            .append(&mut transaction, booked(&["seat:12A", "passenger:ada"]))
            .await
            .expect_err("append should fail");

        assert!(source_message(&error).contains("`repeatable read`"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_rollback_records_nothing(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;
        let _ = append_through(
            &selection,
            &mut transaction,
            booked(&["seat:12A", "passenger:ada"]),
        )
        .await;

        transaction
            .rollback()
            .await
            .expect("the rollback should succeed");
        let events = recorded(&log).await;

        assert!(events.is_empty());
    }

    #[sqlx::test(migrations = false)]
    async fn append_with_selected_events_before_the_selection_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:12A", "passenger:ada"])).await;
        append(&log, released(&["seat:12A", "passenger:ada"])).await;
        let mut transaction = begin(&pool).await;
        let selection =
            select_for_booking(&mut transaction, &["seat:12A", "passenger:grace"]).await;

        let outcome = append_through(
            &selection,
            &mut transaction,
            booked(&["seat:12A", "passenger:grace"]),
        )
        .await;

        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn book_if_free_after_the_release_of_the_seat_returns_recorded(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:12A", "passenger:ada"])).await;
        append(&log, released(&["seat:12A", "passenger:ada"])).await;

        let outcome = book_if_free(&pool, &["seat:12A", "passenger:grace"]).await;

        assert_eq!(outcome, Some(AppendOutcome::Recorded));
    }

    #[sqlx::test(migrations = false)]
    async fn book_if_free_for_a_passenger_with_a_seat_returns_none(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:14C", "passenger:grace"])).await;

        let outcome = book_if_free(&pool, &["seat:12A", "passenger:grace"]).await;

        assert_eq!(outcome, None);
    }

    #[sqlx::test(migrations = false)]
    async fn book_if_free_with_an_occupied_seat_returns_none(pool: PgPool) {
        let log = migrated_log(&pool).await;
        append(&log, booked(&["seat:12A", "passenger:ada"])).await;

        let outcome = book_if_free(&pool, &["seat:12A", "passenger:grace"]).await;

        assert_eq!(outcome, None);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<TransactionalSelection>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<TransactionalSelection>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<TransactionalSelection>();
    }

    #[sqlx::test(migrations = false)]
    async fn select_in_transaction_outside_transaction_returns_the_sqlstate_of_the_rejection(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let error = select_in_transaction(&mut connection, &booking_query(&["seat:12A"]))
            .await
            .expect_err("select_in_transaction should fail");

        assert_eq!(select_sqlstate(&error).as_deref(), Some("25P01"));
    }

    #[sqlx::test(migrations = false)]
    async fn select_in_transaction_returns_an_event_that_the_transaction_recorded(pool: PgPool) {
        migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        let event = booked(&["seat:12A", "passenger:grace"]);
        append_in_transaction(&mut transaction, event.clone())
            .await
            .expect("append_in_transaction should succeed");

        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;

        assert_eq!(events_of(selection.events()), [event]);
    }

    #[sqlx::test(migrations = false)]
    async fn select_in_transaction_returns_the_events_of_each_item_in_the_order_of_recording(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let of_the_seat = booked(&["seat:12A", "passenger:grace"]);
        let of_the_passenger = booked(&["seat:14C", "passenger:ada"]);
        append(&log, of_the_seat.clone()).await;
        append(&log, booked(&["seat:20F", "passenger:edsger"])).await;
        append(&log, of_the_passenger.clone()).await;
        let mut transaction = begin(&pool).await;

        let selection = select_for_booking(&mut transaction, &["seat:12A", "passenger:ada"]).await;

        assert_eq!(
            events_of(selection.events()),
            [of_the_seat, of_the_passenger]
        );
    }

    #[sqlx::test(migrations = false)]
    async fn select_in_transaction_without_schema_returns_the_sqlstate_of_the_missing_table(
        pool: PgPool,
    ) {
        let mut transaction = begin(&pool).await;

        let error = select_in_transaction(&mut transaction, &booking_query(&["seat:12A"]))
            .await
            .expect_err("select_in_transaction should fail");

        assert_eq!(select_sqlstate(&error).as_deref(), Some("42P01"));
    }
}
