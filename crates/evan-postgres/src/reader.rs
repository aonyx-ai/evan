//! The reader that returns the events of a store in PostgreSQL

use async_trait::async_trait;
use evan::{Event, ReadEventError};
use sqlx::PgPool;

use crate::database;

/// The statement that reads the first event after a position
///
/// A rolled-back append leaves a gap in the positions. The statement asks for
/// the next higher position and not for the position plus one, so a gap does
/// not stop the reader.
const SELECT_NEXT_EVENT: &str = "SELECT position, kind, payload FROM evan_events WHERE position > \
                                 $1 ORDER BY position LIMIT 1";

/// The reader of a [`Store`], which returns its events in the order of
/// recording
///
/// A reader keeps its place only in the memory of the process. Each call to
/// `next` takes a connection from the pool for one statement. The reader
/// holds no connection between two calls.
///
/// [`Store`]: crate::Store
#[derive(Debug)]
pub(crate) struct Reader {
    /// The pool of connections to the database that holds the events
    pool: PgPool,

    /// The position of the event that the reader returned last
    ///
    /// The value is a column of the table of events. Positions start at 1, so
    /// the value 0 is before the first event.
    position: i64,
}

impl Reader {
    /// Creates a reader before the first event of the store in a pool
    pub(crate) fn new(pool: PgPool) -> Self {
        Self { pool, position: 0 }
    }
}

#[async_trait]
impl evan::Reader for Reader {
    /// Returns the next event of the store, or `None` when no event is left
    ///
    /// If no event is left, the function returns `None` after one statement.
    /// After an error, the reader keeps its place.
    async fn next(&mut self) -> Result<Option<Event>, ReadEventError> {
        let next = sqlx::query_as::<_, (i64, String, Vec<u8>)>(SELECT_NEXT_EVENT)
            .bind(self.position)
            .fetch_optional(&self.pool)
            .await
            .map_err(database::read_error)?;

        let Some((position, kind, payload)) = next else {
            return Ok(None);
        };
        self.position = position;

        Ok(Some(Event::builder().kind(kind).payload(payload).build()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{Event, Log, ReadEventError, Subscription};
    use sqlx::PgPool;

    use super::Reader;
    use crate::database;
    use crate::{Store, migrate};

    fn variant(error: &ReadEventError) -> &'static str {
        match error {
            ReadEventError::StoreUnavailable { .. } => "store unavailable",
            ReadEventError::StoreFailed { .. } => "store failed",
        }
    }

    fn sqlstate(error: &ReadEventError) -> Option<String> {
        match error {
            ReadEventError::StoreFailed { source } => database::sqlstate(source.as_ref()),
            ReadEventError::StoreUnavailable { .. } => None,
        }
    }

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    async fn migrated_log(pool: PgPool) -> Log {
        migrate(&pool).await.expect("migrate should succeed");

        Log::new(Store::new(pool))
    }

    async fn append(log: &Log, kind: &str) {
        log.append(event(kind))
            .await
            .expect("append should succeed");
    }

    async fn remaining(subscription: &mut Subscription) -> Vec<Event> {
        let mut events = Vec::new();

        while let Some(event) = subscription.next().await.expect("next should succeed") {
            events.push(event);
        }

        events
    }

    async fn hide_table(pool: &PgPool) {
        sqlx::query("ALTER TABLE evan_events RENAME TO evan_events_hidden")
            .execute(pool)
            .await
            .expect("the table should be renamed");
    }

    async fn restore_table(pool: &PgPool) {
        sqlx::query("ALTER TABLE evan_events_hidden RENAME TO evan_events")
            .execute(pool)
            .await
            .expect("the table should be renamed");
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Reader>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Reader>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Reader>();
    }

    #[sqlx::test(migrations = false)]
    async fn next_after_caught_up_and_append_returns_the_new_event(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut subscription = log.subscribe();
        append(&log, "account.opened").await;
        remaining(&mut subscription).await;

        append(&log, "account.closed").await;
        let next = subscription.next().await.expect("next should succeed");

        assert_eq!(next, Some(event("account.closed")));
    }

    #[sqlx::test(migrations = false)]
    async fn next_after_caught_up_returns_none(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut subscription = log.subscribe();
        append(&log, "account.opened").await;
        remaining(&mut subscription).await;

        let next = subscription.next().await.expect("next should succeed");

        assert_eq!(next, None);
    }

    #[sqlx::test(migrations = false)]
    async fn next_after_error_returns_the_event_after_the_last_returned(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        append(&log, "account.opened").await;
        append(&log, "account.closed").await;
        let mut subscription = log.subscribe();
        subscription.next().await.expect("next should succeed");
        hide_table(&pool).await;
        subscription.next().await.expect_err("next should fail");
        restore_table(&pool).await;

        let next = subscription.next().await.expect("next should succeed");

        assert_eq!(next, Some(event("account.closed")));
    }

    #[sqlx::test(migrations = false)]
    async fn next_after_rolled_back_append_skips_the_gap(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        append(&log, "account.opened").await;
        let mut transaction = pool.begin().await.expect("the transaction should begin");
        sqlx::query("INSERT INTO evan_events (kind, payload) VALUES ('account.lost', '')")
            .execute(&mut *transaction)
            .await
            .expect("the insert should succeed");
        transaction
            .rollback()
            .await
            .expect("the rollback should succeed");
        append(&log, "account.closed").await;

        let events = remaining(&mut log.subscribe()).await;

        assert_eq!(events, [event("account.opened"), event("account.closed")]);
    }

    #[sqlx::test(migrations = false)]
    async fn next_on_empty_log_returns_none(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut subscription = log.subscribe();

        let next = subscription.next().await.expect("next should succeed");

        assert_eq!(next, None);
    }

    #[sqlx::test(migrations = false)]
    async fn next_on_second_subscription_returns_events_that_the_first_returned(pool: PgPool) {
        let log = migrated_log(pool).await;
        append(&log, "account.opened").await;
        append(&log, "account.closed").await;
        let mut first = log.subscribe();
        let mut second = log.subscribe();
        remaining(&mut first).await;

        let events = remaining(&mut second).await;

        assert_eq!(events, [event("account.opened"), event("account.closed")]);
    }

    #[sqlx::test(migrations = false)]
    async fn next_on_subscription_created_before_append_returns_the_event(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut subscription = log.subscribe();

        append(&log, "account.opened").await;
        let next = subscription.next().await.expect("next should succeed");

        assert_eq!(next, Some(event("account.opened")));
    }

    #[sqlx::test(migrations = false)]
    async fn next_returns_each_event_once(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut subscription = log.subscribe();
        append(&log, "account.opened").await;
        subscription.next().await.expect("next should succeed");

        append(&log, "account.renamed").await;
        append(&log, "account.closed").await;
        let events = remaining(&mut subscription).await;

        assert_eq!(events, [event("account.renamed"), event("account.closed")]);
    }

    #[sqlx::test(migrations = false)]
    async fn next_returns_events_in_the_order_of_recording(pool: PgPool) {
        let log = migrated_log(pool).await;
        append(&log, "account.opened").await;
        append(&log, "account.renamed").await;
        append(&log, "account.closed").await;
        let mut subscription = log.subscribe();

        let events = remaining(&mut subscription).await;

        assert_eq!(
            events,
            [
                event("account.opened"),
                event("account.renamed"),
                event("account.closed"),
            ]
        );
    }

    #[sqlx::test(migrations = false)]
    async fn next_with_closed_pool_returns_store_unavailable(pool: PgPool) {
        let mut subscription = Log::new(Store::new(pool.clone())).subscribe();
        pool.close().await;

        let error = subscription.next().await.expect_err("next should fail");

        assert_eq!(variant(&error), "store unavailable");
    }

    #[sqlx::test(migrations = false)]
    async fn next_without_schema_returns_the_sqlstate_of_the_missing_table(pool: PgPool) {
        let log = Log::new(Store::new(pool));
        let mut subscription = log.subscribe();

        let error = subscription.next().await.expect_err("next should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("42P01"));
    }
}
