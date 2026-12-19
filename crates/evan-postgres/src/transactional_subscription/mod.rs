//! The subscription that advances in a transaction of the application
//!
//! A subscription of a [`Log`] saves its place with a statement of its own.
//! Two processes that read with the same name then each handle the same
//! events. A [`TransactionalSubscription`] reads in a different way. It locks
//! the place of its name, returns the next event, and moves the place, all in
//! the transaction of the caller.
//!
//! The lock lets only one transaction at a time advance a name. The commit of
//! the caller saves the new place together with the changes that the caller
//! made for the event. Thus several processes can advance the same name, and
//! the committed data contains the changes of each event one time.
//!
//! [`Log`]: evan::Log

mod advance_subscription_error;

use bon::Builder;
use evan::{Event, Query, SubscriptionName};
use indoc::indoc;
use sqlx::{PgConnection, Postgres, QueryBuilder};

pub use self::advance_subscription_error::AdvanceSubscriptionError;
use crate::condition;
use crate::event_row::{EventRow, event_columns};

/// The statement that PostgreSQL accepts only in a transaction
///
/// Outside a transaction, PostgreSQL rejects `LOCK TABLE`. Thus the function
/// stops before it reads or writes a place, and the caller gets the error of
/// PostgreSQL. In a transaction, the statement takes the weakest lock on the
/// table of places. Each read of the table takes the same lock, so the
/// statement stops no other reader or writer.
const REQUIRE_TRANSACTION: &str = "LOCK TABLE evan_subscriptions IN ACCESS SHARE MODE";

/// The statement that creates the place of a name before its first event
///
/// A row lock needs a row. If the name has no place yet, the statement
/// creates one before the first event. If another transaction creates the
/// same place at the same time, the statement waits until that transaction
/// ends.
const CREATE_PLACE: &str = indoc! {"
    INSERT INTO evan_subscriptions (name, position)
    VALUES ($1, 0)
    ON CONFLICT (name) DO NOTHING
"};

/// The statement that locks the place of a name and reads its position
///
/// The statement waits while another transaction holds the lock. PostgreSQL
/// holds the lock until the transaction of the caller ends.
const LOCK_PLACE: &str = indoc! {"
    SELECT position
    FROM evan_subscriptions
    WHERE name = $1
    FOR UPDATE
"};

/// The statement that moves the place of a name to a position
const MOVE_PLACE: &str = indoc! {"
    UPDATE evan_subscriptions
    SET position = $2
    WHERE name = $1
"};

/// A subscription that advances in a transaction of the application
///
/// A subscription of a [`Log`] saves its place with a statement of its own.
/// Two processes that read with the same name then handle the same events,
/// and each one replaces the place of the other. This subscription reads in
/// a different way. [`advance`] locks the place of the name, returns the
/// next event, and moves the place, all in a transaction of the caller.
///
/// The lock lets only one transaction at a time advance a name. The commit
/// of the caller saves the new place together with the changes that the
/// caller made for the event. Thus several processes can advance the same
/// name, and the committed data contains the changes of each event one time.
///
/// The subscription is a name and a [`Query`]. The database keeps one place
/// under the name. [`advance`] returns the next event after that place that
/// the query selects, and moves the place to that event.
///
/// The subscription holds no connection and no place. Thus a clone is cheap,
/// and each process can build an equal subscription. All of them read and
/// move the same place in the database. Two subscriptions are equal if they
/// have the same name and equal queries.
///
/// The subscription uses the same table of places as a subscription of a
/// [`Log`]. Do not use a name with both at the same time. A subscription of
/// a log takes no lock, and its acknowledgment replaces the place. Thus it
/// can move the place back.
///
/// # Selection
///
/// The query selects an event by its kind and its tags. The documentation of
/// [`Query`] gives the rule. A query without items selects no event, and an
/// item without kinds selects no event.
///
/// The database keeps one place for a name, not one place for each kind or
/// tag. Thus give the full list of kinds that the reader handles, and use an
/// equal query for a name in each process. A task that starts after an event
/// of one kind must still give the full list.
///
/// If the query changes later so that it selects more events, the
/// subscription does not return the new events that are before its place. To
/// read these events, use a new name. A new name starts before the first
/// event of the log.
///
/// [`Log`]: evan::Log
/// [`advance`]: TransactionalSubscription::advance
///
/// # Examples
///
/// ```
/// use evan::{Kind, Query, QueryItem};
/// use evan_postgres::TransactionalSubscription;
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let accounts = QueryItem::builder()
///     .kinds([Kind::new("account.opened"), Kind::new("account.closed")])
///     .build();
/// let subscription = TransactionalSubscription::builder()
///     .name("open-accounts")
///     .query(Query::any_of([accounts]))
///     .build();
///
/// loop {
///     let mut transaction = pool.begin().await?;
///     let Some(event) = subscription.advance(&mut transaction).await? else {
///         break;
///     };
///
///     let change = if event.kind().get() == "account.opened" { 1 } else { -1 };
///     sqlx::query("UPDATE statistics SET open_accounts = open_accounts + $1")
///         .bind(change)
///         .execute(&mut *transaction)
///         .await?;
///     transaction.commit().await?;
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Eq, PartialEq, Debug, Builder)]
pub struct TransactionalSubscription {
    /// The name under which the database keeps the place of the subscription
    #[builder(into)]
    name: SubscriptionName,

    /// The query that selects the events that the subscription returns
    query: Query,
}

impl TransactionalSubscription {
    /// Returns the next event of the subscription and moves its place, in the
    /// transaction of the caller
    ///
    /// The function locks the place that the database keeps under the name.
    /// Then it reads the first event after that place that the query
    /// selects. If it finds an event, it moves the place to that event and
    /// returns the event. A name that has no place yet starts before the
    /// first event of the log.
    ///
    /// If no such event is left, the function returns `None`, and the place
    /// stays. The function does not wait for a new event. The transaction
    /// still holds the lock on the place, so end the transaction before you
    /// call the function again later.
    ///
    /// # Transaction
    ///
    /// Call the function on a connection that has an open transaction. Change
    /// the data of the application for the event on the same connection, then
    /// commit. The commit saves the new place and the changes together. Thus
    /// the committed data contains the changes of each event one time.
    ///
    /// A rollback returns the place to its value before the transaction, so a
    /// later call returns the same events again. Thus the code that handles
    /// an event can run more than one time. A rollback does not undo an
    /// effect outside the database, such as a request to a different service.
    ///
    /// Commit after one event or after a small number of events. A
    /// transaction that handles many events holds its connection and the lock
    /// on the place for a long time.
    ///
    /// # Several Processes
    ///
    /// The lock on the place stays until the transaction ends. If another
    /// transaction advances the same name, the function waits for the end of
    /// that transaction. Then it continues after the events that the other
    /// transaction committed.
    ///
    /// Advance only one name in a transaction. Two transactions that lock the
    /// same two names in a different order wait for each other. PostgreSQL
    /// then ends one of them with the SQLSTATE code `40P01`.
    ///
    /// Use the isolation level `READ COMMITTED`, which is the default of
    /// PostgreSQL. At a stricter level, the function fails with the SQLSTATE
    /// code `40001` if another transaction moved the place after this
    /// transaction started to read. Then roll the transaction back and
    /// repeat it.
    ///
    /// # Cost
    ///
    /// If no item of the query has tags, the function uses the index on the
    /// kind and the position. In this index, it looks for the next event of
    /// each kind of the query. Thus PostgreSQL does not have to read each
    /// event between the place and the next event that the query selects. The
    /// cost of a call increases with the number of kinds of the query.
    ///
    /// If an item of the query has tags, the function can read each event
    /// after the place. It stops at an event that the query selects. If no
    /// such event follows, a call can read the log to its end, and each later
    /// call does the same.
    ///
    /// # Errors
    ///
    /// Returns [`AdvanceSubscriptionError::StoreUnavailable`] if the database
    /// cannot be reached, and [`AdvanceSubscriptionError::StoreFailed`] for
    /// each other fault. The source of the error is the error of `sqlx`,
    /// which contains the diagnostic of PostgreSQL.
    ///
    /// The connection must have an open transaction. The function first runs
    /// `LOCK TABLE evan_subscriptions IN ACCESS SHARE MODE`, which
    /// PostgreSQL accepts only in a transaction. Without one, PostgreSQL
    /// rejects this statement with the SQLSTATE code `25P01`. The function
    /// then returns [`AdvanceSubscriptionError::StoreFailed`] and changes
    /// nothing in the database.
    ///
    /// If a table of the log does not exist, the source has the SQLSTATE
    /// code `42P01`. Usually, the application did not create the tables with
    /// [`migrate`] or [`create_tables`].
    ///
    /// [`create_tables`]: crate::create_tables()
    /// [`migrate`]: crate::migrate()
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::{Kind, Query, QueryItem};
    /// use evan_postgres::TransactionalSubscription;
    ///
    /// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
    /// let opened = QueryItem::builder()
    ///     .kinds([Kind::new("account.opened")])
    ///     .build();
    /// let subscription = TransactionalSubscription::builder()
    ///     .name("opened-accounts")
    ///     .query(Query::any_of([opened]))
    ///     .build();
    ///
    /// let mut transaction = pool.begin().await?;
    /// if subscription.advance(&mut transaction).await?.is_some() {
    ///     sqlx::query("UPDATE statistics SET opened_accounts = opened_accounts + 1")
    ///         .execute(&mut *transaction)
    ///         .await?;
    /// }
    /// transaction.commit().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn advance(
        &self,
        connection: &mut PgConnection,
    ) -> Result<Option<Event>, AdvanceSubscriptionError> {
        self.take_next_event(connection)
            .await
            .map_err(AdvanceSubscriptionError::from_driver)
    }

    /// Returns the next event after the locked place and moves the place to
    /// it
    ///
    /// # Errors
    ///
    /// Returns the error of the driver if a statement fails. PostgreSQL
    /// rejects the first statement if the connection has no open
    /// transaction, so the function then changes nothing.
    async fn take_next_event(
        &self,
        connection: &mut PgConnection,
    ) -> Result<Option<Event>, sqlx::Error> {
        require_transaction(connection).await?;
        let place = lock_place(connection, &self.name).await?;

        let Some(row) = self.next_event(connection, place).await? else {
            return Ok(None);
        };
        let (position, event) = row.into_position_and_event();
        move_place(connection, &self.name, position).await?;

        Ok(Some(event))
    }

    /// Returns the row of the first event after a position that the query
    /// selects
    ///
    /// # Errors
    ///
    /// Returns the error of the driver if the statement fails.
    async fn next_event(
        &self,
        connection: &mut PgConnection,
        position: i64,
    ) -> Result<Option<EventRow>, sqlx::Error> {
        self.select_next_event(position)
            .build_query_as::<EventRow>()
            .fetch_optional(connection)
            .await
    }

    /// Returns the statement that reads the first event after a position
    /// that the query selects
    ///
    /// For each kind of an item without tags, the statement looks for the
    /// first later position in the index on the kind and the position. Thus,
    /// if no item of the query has tags, PostgreSQL does not have to read each
    /// event after the position.
    fn select_next_event(&self, position: i64) -> QueryBuilder<Postgres> {
        let mut statement = QueryBuilder::new(concat!(
            "SELECT ",
            event_columns!(),
            " FROM evan_events WHERE position > "
        ));
        statement.push_bind(position).push(" AND ");
        condition::push_first_selected_after(&mut statement, &self.query, position);
        statement.push(" ORDER BY position LIMIT 1");

        statement
    }
}

/// Makes sure that the connection has an open transaction
///
/// # Errors
///
/// Returns the error of the driver if the statement fails. PostgreSQL
/// rejects the statement if the connection has no open transaction.
async fn require_transaction(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query(REQUIRE_TRANSACTION).execute(connection).await?;

    Ok(())
}

/// Locks the place of a name and returns its position
///
/// If the name has no place yet, the function creates one before the first
/// event.
///
/// # Errors
///
/// Returns the error of the driver if a statement fails.
async fn lock_place(
    connection: &mut PgConnection,
    name: &SubscriptionName,
) -> Result<i64, sqlx::Error> {
    sqlx::query(CREATE_PLACE)
        .bind(name.get())
        .execute(&mut *connection)
        .await?;

    sqlx::query_scalar::<_, i64>(LOCK_PLACE)
        .bind(name.get())
        .fetch_one(connection)
        .await
}

/// Moves the place of a name to a position
///
/// # Errors
///
/// Returns the error of the driver if the statement fails.
async fn move_place(
    connection: &mut PgConnection,
    name: &SubscriptionName,
    position: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(MOVE_PLACE)
        .bind(name.get())
        .bind(position)
        .execute(connection)
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{Event, Kind, Log, Query, QueryItem, SubscriptionName, Tag};
    use indoc::indoc;
    use sqlx::postgres::PgConnection;
    use sqlx::{PgPool, Postgres, Transaction};

    use super::{AdvanceSubscriptionError, TransactionalSubscription, lock_place, move_place};
    use crate::database;
    use crate::join::join;
    use crate::{Store, migrate};

    /// The limit of pages for one lookup of a subscription with two kinds
    ///
    /// The lookup reads the index on the kind and the position one time for
    /// each kind, from the root of the index to one leaf. Thus its count of
    /// pages follows the depth of the index, and not the number of events
    /// after the place. A lookup that walks the log of the test reads more
    /// than 100 pages. A lookup reads one page or more, so a count of zero
    /// shows that PostgreSQL does not count the pages.
    const PAGE_LIMIT: i64 = 10;

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn kind(event: Option<&Event>) -> Option<&str> {
        event.map(|event| event.kind().get())
    }

    fn kinds(events: &[Event]) -> Vec<&str> {
        events.iter().map(|event| event.kind().get()).collect()
    }

    fn name() -> SubscriptionName {
        SubscriptionName::new("accounts")
    }

    fn item(kinds: &[&str], tags: &[&str]) -> QueryItem {
        QueryItem::builder()
            .kinds(kinds.iter().map(|kind| Kind::new(*kind)))
            .tags(tags.iter().map(|tag| Tag::new(*tag)))
            .build()
    }

    fn query(kinds: &[&str], tags: &[&str]) -> Query {
        Query::any_of([item(kinds, tags)])
    }

    fn subscription() -> TransactionalSubscription {
        subscription_with_tags(&[])
    }

    fn subscription_to(kinds: &[&str]) -> TransactionalSubscription {
        TransactionalSubscription::builder()
            .name(name())
            .query(query(kinds, &[]))
            .build()
    }

    fn subscription_with_tags(tags: &[&str]) -> TransactionalSubscription {
        TransactionalSubscription::builder()
            .name(name())
            .query(query(&["account.opened", "account.closed"], tags))
            .build()
    }

    fn tagged(kind: &str, tags: &[&str]) -> Event {
        Event::builder()
            .kind(kind)
            .tags(tags.iter().map(|tag| Tag::new(*tag)))
            .payload(Vec::new())
            .build()
    }

    fn variant(error: &AdvanceSubscriptionError) -> &'static str {
        match error {
            AdvanceSubscriptionError::StoreUnavailable { .. } => "store unavailable",
            AdvanceSubscriptionError::StoreFailed { .. } => "store failed",
        }
    }

    fn sqlstate(error: &AdvanceSubscriptionError) -> Option<String> {
        match error {
            AdvanceSubscriptionError::StoreFailed { source } => database::sqlstate(source.as_ref()),
            AdvanceSubscriptionError::StoreUnavailable { .. } => None,
        }
    }

    async fn log_with_events(pool: &PgPool, kinds: &[&str]) -> Log {
        migrate(pool).await.expect("migrate should succeed");
        let log = Log::new(Store::new(pool.clone()));

        for kind in kinds {
            log.append(event(kind))
                .await
                .expect("append should succeed");
        }

        log
    }

    /// Fills the log with 10,000 events, of which only the first 1,000 have
    /// the kind `account.opened`
    ///
    /// The statistics then tell the planner that each tenth event has this
    /// kind. Thus the planner expects such an event soon after each position.
    /// It then reads the events in the order of the log when a statement lets
    /// it. With a smaller share of the kind, the planner can select a cheap
    /// plan here for a statement that walks a larger log. The events after
    /// position 1,000 fill more than 100 pages.
    ///
    /// The table gets no automatic vacuum, so each run of a test measures the
    /// same state of the table.
    async fn log_with_a_kind_that_stops(pool: &PgPool) {
        log_with_events(pool, &[]).await;
        stop_automatic_vacuum(pool).await;
        record_many(pool, "account.opened", 1_000).await;
        record_many(pool, "account.renamed", 9_000).await;
        analyze_events(pool).await;
    }

    async fn log_with_tagged_events(pool: &PgPool, events: Vec<Event>) -> Log {
        let log = log_with_events(pool, &[]).await;

        for event in events {
            log.append(event).await.expect("append should succeed");
        }

        log
    }

    /// Records a number of events of one kind with one statement
    ///
    /// A test that needs a log of many pages cannot append each event with a
    /// statement of its own, because that takes too long.
    async fn record_many(pool: &PgPool, kind: &str, count: i32) {
        sqlx::query(indoc! {"
            INSERT INTO evan_events (id, kind, tags, payload)
            SELECT gen_random_uuid(), $1, '{}', ''
            FROM generate_series(1, $2)
        "})
        .bind(kind)
        .bind(count)
        .execute(pool)
        .await
        .expect("the events should be recorded");
    }

    /// Stops the automatic vacuum and the automatic collection of statistics
    /// for the table of events
    ///
    /// A vacuum marks pages of the table as all-visible, and the planner then
    /// expects a lower cost for some plans. A lookup that walks the log in a
    /// table without a vacuum can thus get a different plan after a vacuum.
    /// PostgreSQL starts the automatic vacuum at a time that a test does not
    /// control. Thus a test of the plan stops it before it fills the table.
    async fn stop_automatic_vacuum(pool: &PgPool) {
        sqlx::query("ALTER TABLE evan_events SET (autovacuum_enabled = false)")
            .execute(pool)
            .await
            .expect("the automatic vacuum should stop");
    }

    /// Collects the statistics of the table of events, and does not vacuum
    /// the table
    ///
    /// In this state, the statistics tell the planner the kinds of the log,
    /// and they tell it that no page is all-visible.
    async fn analyze_events(pool: &PgPool) {
        sqlx::query("ANALYZE evan_events")
            .execute(pool)
            .await
            .expect("the statistics should be collected");
    }

    /// Returns the number of pages of the table of events and of its indexes
    /// that the transaction of a connection requested
    ///
    /// PostgreSQL counts each request of a page, also when the page is in
    /// memory. The number can include requests from before the transaction,
    /// so a test compares two numbers of one transaction.
    async fn requested_pages(connection: &mut PgConnection) -> i64 {
        sqlx::query_scalar::<_, i64>(indoc! {"
            SELECT COALESCE(sum(pg_stat_get_xact_blocks_fetched(relation)), 0)::BIGINT
            FROM (
                SELECT 'evan_events'::REGCLASS::OID AS relation
                UNION ALL
                SELECT indexrelid FROM pg_index WHERE indrelid = 'evan_events'::REGCLASS
            ) AS relations
        "})
        .fetch_one(connection)
        .await
        .expect("the count of pages should succeed")
    }

    /// Returns the number of pages of the table of events and of its indexes
    /// that one call of `advance` reads
    async fn pages_of_advance(
        subscription: &TransactionalSubscription,
        connection: &mut PgConnection,
    ) -> i64 {
        let before = requested_pages(connection).await;
        subscription
            .advance(connection)
            .await
            .expect("advance should succeed");

        requested_pages(connection).await - before
    }

    async fn remaining_of(
        subscription: &TransactionalSubscription,
        connection: &mut PgConnection,
    ) -> Vec<Event> {
        let mut events = Vec::new();

        while let Some(event) = subscription
            .advance(connection)
            .await
            .expect("advance should succeed")
        {
            events.push(event);
        }

        events
    }

    async fn begin(pool: &PgPool) -> Transaction<'static, Postgres> {
        pool.begin().await.expect("the transaction should begin")
    }

    async fn commit(transaction: Transaction<'static, Postgres>) {
        transaction
            .commit()
            .await
            .expect("the commit should succeed");
    }

    async fn next(connection: &mut PgConnection) -> Option<Event> {
        subscription()
            .advance(connection)
            .await
            .expect("advance should succeed")
    }

    async fn remaining(connection: &mut PgConnection) -> Vec<Event> {
        let mut events = Vec::new();

        while let Some(event) = next(connection).await {
            events.push(event);
        }

        events
    }

    async fn saved_places(pool: &PgPool) -> i64 {
        sqlx::query_scalar::<_, i64>(indoc! {"
            SELECT count(*)
            FROM evan_subscriptions
        "})
        .fetch_one(pool)
        .await
        .expect("the count should succeed")
    }

    /// Makes a wait for a lock fail in the transaction of a connection
    ///
    /// Without the lock on the place, a test of the lock waits forever. With
    /// this limit, that test fails.
    async fn limit_lock_wait(connection: &mut PgConnection) {
        sqlx::query("SET LOCAL lock_timeout = '5s'")
            .execute(connection)
            .await
            .expect("the limit should be set");
    }

    /// Makes PostgreSQL use a generic plan for each statement in the
    /// transaction of a connection
    ///
    /// PostgreSQL makes the first plans of a statement for the values of its
    /// parameters. After some runs of the statement on one connection, it can
    /// change to a generic plan, which it makes without these values. An
    /// application advances a subscription many times, so its statements can
    /// get this plan.
    async fn force_generic_plan(connection: &mut PgConnection) {
        sqlx::query("SET LOCAL plan_cache_mode = force_generic_plan")
            .execute(connection)
            .await
            .expect("the mode of the plans should be set");
    }

    async fn move_to_last_event_of_kind(connection: &mut PgConnection, kind: &str) {
        let position = sqlx::query_scalar::<_, i64>(indoc! {"
            SELECT max(position)
            FROM evan_events
            WHERE kind = $1
        "})
        .bind(kind)
        .fetch_one(&mut *connection)
        .await
        .expect("the log should hold an event of the kind");

        lock_place(connection, &name())
            .await
            .expect("the lock should be taken");
        move_place(connection, &name(), position)
            .await
            .expect("the place should move");
    }

    async fn move_to_second_event(connection: &mut PgConnection) {
        let position = sqlx::query_scalar::<_, i64>(indoc! {"
            SELECT position
            FROM evan_events
            ORDER BY position
            OFFSET 1
            LIMIT 1
        "})
        .fetch_one(&mut *connection)
        .await
        .expect("the log should hold a second event");

        move_place(connection, &name(), position)
            .await
            .expect("the place should move");
    }

    async fn pause(pool: &PgPool) {
        sqlx::query("SELECT pg_sleep(0.5)")
            .execute(pool)
            .await
            .expect("the pause should succeed");
    }

    #[sqlx::test(migrations = false)]
    async fn advance_after_commit_lets_a_subscription_continue_after_the_event(pool: PgPool) {
        let log = log_with_events(&pool, &["account.opened", "account.closed"]).await;
        let mut transaction = begin(&pool).await;
        next(&mut transaction).await;
        commit(transaction).await;

        let next = log
            .subscribe(name())
            .next()
            .await
            .expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.closed"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_after_commit_returns_the_next_event(pool: PgPool) {
        log_with_events(&pool, &["account.opened", "account.closed"]).await;
        let mut transaction = begin(&pool).await;
        next(&mut transaction).await;
        commit(transaction).await;
        let mut transaction = begin(&pool).await;

        let next = next(&mut transaction).await;

        assert_eq!(kind(next.as_ref()), Some("account.closed"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_after_last_event_returns_none(pool: PgPool) {
        log_with_events(&pool, &["account.opened"]).await;
        let mut transaction = begin(&pool).await;
        next(&mut transaction).await;

        let next = next(&mut transaction).await;

        assert_eq!(next, None);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_after_rollback_returns_the_same_event(pool: PgPool) {
        log_with_events(&pool, &["account.opened", "account.closed"]).await;
        let mut transaction = begin(&pool).await;
        next(&mut transaction).await;
        transaction
            .rollback()
            .await
            .expect("the rollback should succeed");
        let mut transaction = begin(&pool).await;

        let next = next(&mut transaction).await;

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_in_one_transaction_returns_the_events_in_the_order_of_recording(pool: PgPool) {
        log_with_events(&pool, &["account.opened", "account.closed"]).await;
        let mut transaction = begin(&pool).await;

        let events = remaining(&mut transaction).await;

        assert_eq!(kinds(&events), ["account.opened", "account.closed"]);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_on_empty_log_returns_none(pool: PgPool) {
        log_with_events(&pool, &[]).await;
        let mut transaction = begin(&pool).await;

        let next = next(&mut transaction).await;

        assert_eq!(next, None);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_on_one_name_keeps_the_place_of_another_name(pool: PgPool) {
        log_with_events(&pool, &["account.opened"]).await;
        let mut transaction = begin(&pool).await;
        next(&mut transaction).await;
        commit(transaction).await;
        let statistics = TransactionalSubscription::builder()
            .name("statistics")
            .query(query(&["account.opened"], &[]))
            .build();
        let mut transaction = begin(&pool).await;

        let next = statistics
            .advance(&mut transaction)
            .await
            .expect("advance should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_outside_transaction_keeps_the_place(pool: PgPool) {
        log_with_events(&pool, &["account.opened"]).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");
        subscription()
            .advance(&mut connection)
            .await
            .expect_err("advance should fail");
        let mut transaction = begin(&pool).await;

        let next = next(&mut transaction).await;

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_outside_transaction_on_empty_log_returns_store_failed(pool: PgPool) {
        log_with_events(&pool, &[]).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let error = subscription()
            .advance(&mut connection)
            .await
            .expect_err("advance should fail");

        assert_eq!(variant(&error), "store failed");
    }

    #[sqlx::test(migrations = false)]
    async fn advance_outside_transaction_returns_the_sqlstate_of_the_rejection(pool: PgPool) {
        log_with_events(&pool, &["account.opened"]).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let error = subscription()
            .advance(&mut connection)
            .await
            .expect_err("advance should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("25P01"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_outside_transaction_saves_no_place(pool: PgPool) {
        log_with_events(&pool, &[]).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");
        subscription()
            .advance(&mut connection)
            .await
            .expect_err("advance should fail");

        let places = saved_places(&pool).await;

        assert_eq!(places, 0);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_returns_the_payload_of_the_event(pool: PgPool) {
        let log = log_with_events(&pool, &[]).await;
        let recorded = Event::builder()
            .kind("account.opened")
            .payload(vec![0x00, 0xff, 0x7b])
            .build();
        log.append(recorded.clone())
            .await
            .expect("append should succeed");
        let mut transaction = begin(&pool).await;

        let next = next(&mut transaction).await;

        assert_eq!(next, Some(recorded));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_returns_the_tags_of_the_event(pool: PgPool) {
        let recorded = tagged("account.opened", &["user:ada", "account:123"]);
        log_with_tagged_events(&pool, vec![recorded.clone()]).await;
        let mut transaction = begin(&pool).await;

        let next = next(&mut transaction).await;

        assert_eq!(next, Some(recorded));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_skips_events_of_other_kinds(pool: PgPool) {
        let recorded = ["account.renamed", "account.opened", "user.created"];
        log_with_events(&pool, &recorded).await;
        let mut transaction = begin(&pool).await;

        let events = remaining(&mut transaction).await;

        assert_eq!(kinds(&events), ["account.opened"]);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_while_a_transaction_holds_a_new_place_continues_after_its_event(pool: PgPool) {
        log_with_events(&pool, &["account.opened", "account.closed"]).await;
        let mut first = begin(&pool).await;
        next(&mut first).await;
        let mut second = begin(&pool).await;

        let (next, ()) = join(next(&mut second), async {
            pause(&pool).await;
            commit(first).await;
        })
        .await;

        assert_eq!(kind(next.as_ref()), Some("account.closed"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_while_a_transaction_holds_a_saved_place_continues_after_its_event(
        pool: PgPool,
    ) {
        let recorded = ["account.opened", "account.closed", "account.opened"];
        log_with_events(&pool, &recorded).await;
        let mut earlier = begin(&pool).await;
        next(&mut earlier).await;
        commit(earlier).await;
        let mut first = begin(&pool).await;
        next(&mut first).await;
        let mut second = begin(&pool).await;

        let (next, ()) = join(next(&mut second), async {
            pause(&pool).await;
            commit(first).await;
        })
        .await;

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_while_a_transaction_holds_only_the_lock_continues_after_its_later_move(
        pool: PgPool,
    ) {
        let recorded = ["account.opened", "account.closed", "account.opened"];
        log_with_events(&pool, &recorded).await;
        let mut earlier = begin(&pool).await;
        next(&mut earlier).await;
        commit(earlier).await;
        let mut first = begin(&pool).await;
        limit_lock_wait(&mut first).await;
        lock_place(&mut first, &name())
            .await
            .expect("the lock should be taken");
        let mut second = begin(&pool).await;

        let (next, ()) = join(next(&mut second), async {
            pause(&pool).await;
            move_to_second_event(&mut first).await;
            commit(first).await;
        })
        .await;

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_a_generic_plan_and_no_later_event_reads_fewer_pages_than_the_limit(
        pool: PgPool,
    ) {
        log_with_a_kind_that_stops(&pool).await;
        let mut transaction = begin(&pool).await;
        move_to_last_event_of_kind(&mut transaction, "account.opened").await;
        force_generic_plan(&mut transaction).await;

        let pages = pages_of_advance(&subscription(), &mut transaction).await;

        assert!(
            (1..PAGE_LIMIT).contains(&pages),
            "the lookup read {pages} pages"
        );
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_a_kind_added_later_skips_its_events_before_the_place(pool: PgPool) {
        log_with_events(&pool, &["account.opened", "account.closed"]).await;
        let mut transaction = begin(&pool).await;
        subscription_to(&["account.closed"])
            .advance(&mut transaction)
            .await
            .expect("advance should succeed");
        commit(transaction).await;
        let mut transaction = begin(&pool).await;

        let next = subscription_to(&["account.opened", "account.closed"])
            .advance(&mut transaction)
            .await
            .expect("advance should succeed");

        assert_eq!(next, None);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_an_item_with_tags_and_an_item_without_tags_returns_the_events_of_both(
        pool: PgPool,
    ) {
        let invited = tagged("user.invited", &["user:ada"]);
        let opened = tagged("account.opened", &["account:123"]);
        let invited_again = tagged("user.invited", &["user:grace"]);
        let closed = tagged("account.closed", &[]);
        let events = vec![
            invited.clone(),
            opened.clone(),
            tagged("account.opened", &["account:456"]),
            invited_again.clone(),
            closed.clone(),
        ];
        log_with_tagged_events(&pool, events).await;
        let subscription = TransactionalSubscription::builder()
            .name(name())
            .query(Query::any_of([
                item(&["account.opened"], &["account:123"]),
                item(&["user.invited", "account.closed"], &[]),
            ]))
            .build();
        let mut transaction = begin(&pool).await;

        let events = remaining_of(&subscription, &mut transaction).await;

        assert_eq!(events, [invited, opened, invited_again, closed]);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_no_items_returns_none(pool: PgPool) {
        log_with_events(&pool, &["account.opened"]).await;
        let subscription = TransactionalSubscription::builder()
            .name(name())
            .query(Query::any_of([]))
            .build();
        let mut transaction = begin(&pool).await;

        let next = subscription
            .advance(&mut transaction)
            .await
            .expect("advance should succeed");

        assert_eq!(next, None);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_no_kinds_returns_none(pool: PgPool) {
        log_with_events(&pool, &["account.opened"]).await;
        let mut transaction = begin(&pool).await;

        let next = subscription_to(&[])
            .advance(&mut transaction)
            .await
            .expect("advance should succeed");

        assert_eq!(next, None);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_several_tags_returns_only_the_events_that_have_each_of_them(
        pool: PgPool,
    ) {
        let closed = tagged("account.closed", &["account:123", "team:core", "user:ada"]);
        let events = vec![tagged("account.opened", &["account:123"]), closed.clone()];
        log_with_tagged_events(&pool, events).await;
        let subscription = subscription_with_tags(&["account:123", "user:ada"]);
        let mut transaction = begin(&pool).await;

        let events = remaining_of(&subscription, &mut transaction).await;

        assert_eq!(events, [closed]);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_tag_skips_events_of_other_kinds(pool: PgPool) {
        let events = vec![
            tagged("account.renamed", &["account:123"]),
            tagged("account.opened", &["account:123"]),
        ];
        log_with_tagged_events(&pool, events).await;
        let subscription = subscription_with_tags(&["account:123"]);
        let mut transaction = begin(&pool).await;

        let events = remaining_of(&subscription, &mut transaction).await;

        assert_eq!(kinds(&events), ["account.opened"]);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_tag_skips_events_without_the_tag(pool: PgPool) {
        let events = vec![
            tagged("account.opened", &["account:123"]),
            tagged("account.closed", &["account:456"]),
            tagged("account.closed", &[]),
        ];
        log_with_tagged_events(&pool, events).await;
        let subscription = subscription_with_tags(&["account:123"]);
        let mut transaction = begin(&pool).await;

        let events = remaining_of(&subscription, &mut transaction).await;

        assert_eq!(kinds(&events), ["account.opened"]);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_two_items_returns_the_events_that_one_of_them_selects(pool: PgPool) {
        let opened = tagged("account.opened", &["account:123"]);
        let invited = tagged("user.invited", &["user:ada"]);
        let events = vec![
            opened.clone(),
            tagged("account.opened", &["account:456"]),
            tagged("user.invited", &["user:grace"]),
            invited.clone(),
        ];
        log_with_tagged_events(&pool, events).await;
        let subscription = TransactionalSubscription::builder()
            .name(name())
            .query(Query::any_of([
                item(&["account.opened"], &["account:123"]),
                item(&["user.invited"], &["user:ada"]),
            ]))
            .build();
        let mut transaction = begin(&pool).await;

        let events = remaining_of(&subscription, &mut transaction).await;

        assert_eq!(events, [opened, invited]);
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_two_items_without_tags_and_no_later_event_reads_fewer_pages_than_the_limit(
        pool: PgPool,
    ) {
        log_with_a_kind_that_stops(&pool).await;
        let subscription = TransactionalSubscription::builder()
            .name(name())
            .query(Query::any_of([
                item(&["account.opened"], &[]),
                item(&["account.closed"], &[]),
            ]))
            .build();
        let mut transaction = begin(&pool).await;
        move_to_last_event_of_kind(&mut transaction, "account.opened").await;

        let pages = pages_of_advance(&subscription, &mut transaction).await;

        assert!(
            (1..PAGE_LIMIT).contains(&pages),
            "the lookup read {pages} pages"
        );
    }

    #[sqlx::test(migrations = false)]
    async fn advance_with_two_items_without_tags_returns_the_events_of_both(pool: PgPool) {
        let recorded = [
            "account.opened",
            "account.renamed",
            "account.closed",
            "account.opened",
        ];
        log_with_events(&pool, &recorded).await;
        let subscription = TransactionalSubscription::builder()
            .name(name())
            .query(Query::any_of([
                item(&["account.opened"], &[]),
                item(&["account.closed"], &[]),
            ]))
            .build();
        let mut transaction = begin(&pool).await;

        let events = remaining_of(&subscription, &mut transaction).await;

        assert_eq!(
            kinds(&events),
            ["account.opened", "account.closed", "account.opened"]
        );
    }

    #[sqlx::test(migrations = false)]
    async fn advance_without_a_later_event_of_its_kinds_reads_fewer_pages_than_the_limit(
        pool: PgPool,
    ) {
        log_with_a_kind_that_stops(&pool).await;
        let mut transaction = begin(&pool).await;
        move_to_last_event_of_kind(&mut transaction, "account.opened").await;

        let pages = pages_of_advance(&subscription(), &mut transaction).await;

        assert!(
            (1..PAGE_LIMIT).contains(&pages),
            "the lookup read {pages} pages"
        );
    }

    #[sqlx::test(migrations = false)]
    async fn advance_without_schema_returns_the_sqlstate_of_the_missing_table(pool: PgPool) {
        let mut transaction = begin(&pool).await;

        let error = subscription()
            .advance(&mut transaction)
            .await
            .expect_err("advance should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("42P01"));
    }

    #[sqlx::test(migrations = false)]
    async fn advance_without_tags_returns_events_with_any_tags(pool: PgPool) {
        let events = vec![
            tagged("account.opened", &["account:123"]),
            tagged("account.closed", &[]),
        ];
        log_with_tagged_events(&pool, events).await;
        let mut transaction = begin(&pool).await;

        let events = remaining(&mut transaction).await;

        assert_eq!(kinds(&events), ["account.opened", "account.closed"]);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<TransactionalSubscription>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<TransactionalSubscription>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<TransactionalSubscription>();
    }
}
