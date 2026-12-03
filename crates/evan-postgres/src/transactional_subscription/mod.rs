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

use std::collections::BTreeSet;

use bon::Builder;
use evan::{Event, EventId, Kind, SubscriptionName, Tag};
use indoc::indoc;
use sqlx::PgConnection;
use sqlx::types::Uuid;

pub use self::advance_subscription_error::AdvanceSubscriptionError;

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

/// The statement that reads the first event after a position that has one of
/// the given kinds and each of the given tags
const SELECT_NEXT_EVENT: &str = indoc! {"
    SELECT position, id, kind, tags, payload
    FROM evan_events
    WHERE position > $1 AND kind = ANY($2) AND tags @> $3
    ORDER BY position
    LIMIT 1
"};

/// The statement that moves the place of a name to a position
const MOVE_PLACE: &str = indoc! {"
    UPDATE evan_subscriptions
    SET position = $2
    WHERE name = $1
"};

/// A subscription that advances in a transaction of the application
///
/// The subscription is a name, a list of kinds, and a list of tags. The
/// database keeps one place under the name. [`advance`] returns the next
/// event after that place that the subscription selects, and moves the place
/// to that event.
///
/// The subscription holds no connection and no place. Thus a clone is cheap,
/// and each process can build an equal subscription. All of them read and
/// move the same place in the database. Two subscriptions are equal if they
/// have the same name, the same kinds, and the same tags, in any order.
///
/// The subscription uses the same table of places as a subscription of a
/// [`Log`]. Do not use a name with both at the same time.
///
/// # Selection
///
/// The subscription selects an event that agrees with both lists. The kind of
/// the event must be in the list of kinds. The event must also have each tag
/// in the list of tags. Without kinds, the subscription selects no event.
/// Without tags, it selects the events of its kinds with any tags.
///
/// The database keeps one place for a name, not one place for each kind or
/// tag. Thus give the full list of kinds that the reader handles, and use the
/// same kinds and tags for a name in each process. Do not give only the kind
/// of the event that started the work.
///
/// If the lists change later so that the subscription selects more events,
/// it does not return the new events that are before its place. To read
/// these events, use a new name. A new name starts before the first event of
/// the log.
///
/// [`Log`]: evan::Log
/// [`advance`]: TransactionalSubscription::advance
///
/// # Examples
///
/// ```
/// use evan::Kind;
/// use evan_postgres::TransactionalSubscription;
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let subscription = TransactionalSubscription::builder()
///     .name("open-accounts")
///     .kinds([Kind::new("account.opened"), Kind::new("account.closed")])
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

    /// The kinds of the events that the subscription returns
    ///
    /// The kinds are a set, so the order of the kinds has no meaning, and a
    /// repeated kind counts one time.
    #[builder(with = FromIterator::from_iter)]
    kinds: BTreeSet<Kind>,

    /// The tags that an event must have, so that the subscription returns it
    ///
    /// The tags are a set, as the tags of an event are. Without tags, the
    /// subscription returns the events of its kinds with any tags.
    #[builder(default, with = FromIterator::from_iter)]
    tags: BTreeSet<Tag>,
}

impl TransactionalSubscription {
    /// Returns the next event of the subscription and moves its place, in the
    /// transaction of the caller
    ///
    /// The function locks the place that the database keeps under the name.
    /// Then it reads the first event after that place that the subscription
    /// selects. If it finds an event, it moves the place to
    /// that event and returns the event. If no such event is left, it returns
    /// `None` and the place stays. A name that has no place yet starts before
    /// the first event of the log.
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
    /// same two names in a different order stop each other, and PostgreSQL
    /// ends one of them with an error.
    ///
    /// Use the isolation level `READ COMMITTED`, which is the default of
    /// PostgreSQL. With a stricter level, the function can fail after it
    /// waited for another transaction.
    ///
    /// # Errors
    ///
    /// Returns [`AdvanceSubscriptionError::StoreUnavailable`] if the database
    /// cannot be reached, and [`AdvanceSubscriptionError::StoreFailed`] for
    /// each other fault. The source of the error is the error of `sqlx`,
    /// which contains the diagnostic of PostgreSQL.
    ///
    /// If the connection has no open transaction, PostgreSQL rejects the
    /// first statement of the function. The function then returns
    /// [`AdvanceSubscriptionError::StoreFailed`] and changes nothing in the
    /// database.
    ///
    /// If a table of the log does not exist, the source has the SQLSTATE
    /// code `42P01`. Usually, the application did not call [`migrate`].
    ///
    /// [`migrate`]: crate::migrate()
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Kind;
    /// use evan_postgres::TransactionalSubscription;
    ///
    /// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
    /// let subscription = TransactionalSubscription::builder()
    ///     .name("opened-accounts")
    ///     .kinds([Kind::new("account.opened")])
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

        let Some((position, id, kind, tags, payload)) = self.next_event(connection, place).await?
        else {
            return Ok(None);
        };
        move_place(connection, &self.name, position).await?;

        Ok(Some(
            Event::builder()
                .id(EventId::from_bytes(id.into_bytes()))
                .kind(kind)
                .tags(tags.into_iter().map(Tag::new))
                .payload(payload)
                .build(),
        ))
    }

    /// Returns the columns of the first event after a position that the
    /// subscription selects
    ///
    /// The columns are the position, the id, the kind, the tags, and the
    /// payload of the event.
    ///
    /// # Errors
    ///
    /// Returns the error of the driver if the statement fails.
    async fn next_event(
        &self,
        connection: &mut PgConnection,
        position: i64,
    ) -> Result<Option<(i64, Uuid, String, Vec<String>, Vec<u8>)>, sqlx::Error> {
        let kinds: Vec<&str> = self.kinds.iter().map(Kind::get).collect();
        let tags: Vec<&str> = self.tags.iter().map(Tag::get).collect();

        sqlx::query_as::<_, (i64, Uuid, String, Vec<String>, Vec<u8>)>(SELECT_NEXT_EVENT)
            .bind(position)
            .bind(kinds)
            .bind(tags)
            .fetch_optional(connection)
            .await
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

    use evan::{Event, Kind, Log, SubscriptionName, Tag};
    use indoc::indoc;
    use sqlx::postgres::PgConnection;
    use sqlx::{PgPool, Postgres, Transaction};

    use super::{AdvanceSubscriptionError, TransactionalSubscription, lock_place, move_place};
    use crate::database;
    use crate::join::join;
    use crate::{Store, migrate};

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

    fn subscription() -> TransactionalSubscription {
        TransactionalSubscription::builder()
            .name(name())
            .kinds([Kind::new("account.opened"), Kind::new("account.closed")])
            .build()
    }

    fn subscription_to(kinds: &[&str]) -> TransactionalSubscription {
        let kinds: Vec<Kind> = kinds.iter().map(|kind| Kind::new(*kind)).collect();

        TransactionalSubscription::builder()
            .name(name())
            .kinds(kinds)
            .build()
    }

    fn subscription_with_tags(tags: &[&str]) -> TransactionalSubscription {
        let tags: Vec<Tag> = tags.iter().map(|tag| Tag::new(*tag)).collect();

        TransactionalSubscription::builder()
            .name(name())
            .kinds([Kind::new("account.opened"), Kind::new("account.closed")])
            .tags(tags)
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

    async fn log_with_tagged_events(pool: &PgPool, events: Vec<Event>) -> Log {
        let log = log_with_events(pool, &[]).await;

        for event in events {
            log.append(event).await.expect("append should succeed");
        }

        log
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
            .kinds([Kind::new("account.opened")])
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
    fn build_with_lists_in_a_different_order_gives_an_equal_subscription() {
        let first = TransactionalSubscription::builder()
            .name(name())
            .kinds([Kind::new("account.opened"), Kind::new("account.closed")])
            .tags([Tag::new("account:123"), Tag::new("user:ada")])
            .build();

        let second = TransactionalSubscription::builder()
            .name(name())
            .kinds([Kind::new("account.closed"), Kind::new("account.opened")])
            .tags([Tag::new("user:ada"), Tag::new("account:123")])
            .build();

        assert_eq!(first, second);
    }

    #[test]
    fn build_with_repeated_tag_gives_the_subscription_of_the_single_tag() {
        let repeated = subscription_with_tags(&["account:123", "account:123"]);

        let single = subscription_with_tags(&["account:123"]);

        assert_eq!(repeated, single);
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
