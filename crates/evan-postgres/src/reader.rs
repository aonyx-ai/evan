//! The reader that returns the events of a store in PostgreSQL

use async_trait::async_trait;
use bon::Builder;
use evan::{AcknowledgeEventsError, Event, ReadEventError, SubscriptionName};
use indoc::indoc;
use sqlx::PgPool;

use crate::database;
use crate::event_row::{EventRow, event_columns};

/// The statement that reads the first event after a position
///
/// A rolled-back append leaves a gap in the positions, and so does an append
/// of an event that the table holds already. The statement asks for the next
/// higher position and not for the position plus one, so a gap does not stop
/// the reader.
const SELECT_NEXT_EVENT: &str = concat!(
    "SELECT ",
    event_columns!(),
    " FROM evan_events WHERE position > $1 AND position <= $2 ORDER BY position LIMIT 1"
);

/// The statement that reads the watermark of the log
///
/// No transaction that is still open holds a position at or below the
/// watermark. The reader runs this statement before the statement that reads
/// an event, so the read sees each event that the watermark covers.
pub(crate) const SELECT_WATERMARK: &str = "SELECT evan_watermark()";

/// The statement that reads the position that is saved under a name
const SELECT_SAVED_POSITION: &str = indoc! {"
    SELECT position
    FROM evan_subscriptions
    WHERE name = $1
"};

/// The statement that saves a position under a name
///
/// The statement replaces the position that was saved under the name.
const SAVE_POSITION: &str = indoc! {"
    INSERT INTO evan_subscriptions (name, position)
    VALUES ($1, $2)
    ON CONFLICT (name) DO UPDATE
        SET position = EXCLUDED.position
"};

/// The reader of a [`Store`], which returns its events in the order of
/// recording
///
/// A reader reads its saved place from the database in its first call to
/// `next`. After that, it moves its place only in the memory of the process,
/// until `acknowledge` saves the place. `acknowledge` writes to the database
/// only after `next` returned an event. Each call takes a connection from the
/// pool for its statements. The reader holds no connection between two calls.
///
/// [`Store`]: crate::Store
#[derive(Debug, Builder)]
pub(crate) struct Reader {
    /// The pool of connections to the database that holds the events
    pool: PgPool,

    /// The name under which the database keeps the place of the reader
    name: SubscriptionName,

    /// The position of the event that the reader returned last
    ///
    /// The value is a column of the table of events. Positions start at 1, so
    /// the value 0 is before the first event. The value is `None` until the
    /// reader has read its saved place from the database.
    #[builder(skip)]
    position: Option<i64>,

    /// The position that the next call to `acknowledge` saves
    ///
    /// The value is `None` while the reader has returned no event after its
    /// last successful acknowledgment. Then the reader has no place to save.
    #[builder(skip)]
    unacknowledged: Option<i64>,

    /// The highest watermark that the reader has read
    ///
    /// Each position at or below a watermark is final, so the reader reads
    /// a new watermark only after it passed this one.
    #[builder(skip)]
    watermark: i64,
}

impl Reader {
    /// Returns the place of the reader
    ///
    /// The first call reads the place that is saved under the name of the
    /// reader. If no place is saved, the reader starts before the first
    /// event.
    ///
    /// # Errors
    ///
    /// Returns the error of the driver if the statement fails. The reader
    /// then has no place yet, and the next call reads the saved place again.
    async fn position(&mut self) -> Result<i64, sqlx::Error> {
        if let Some(position) = self.position {
            return Ok(position);
        }

        let saved = sqlx::query_scalar::<_, i64>(SELECT_SAVED_POSITION)
            .bind(self.name.get())
            .fetch_optional(&self.pool)
            .await?;
        let position = saved.unwrap_or(0);
        self.position = Some(position);

        Ok(position)
    }
}

#[async_trait]
impl evan::Reader for Reader {
    /// Saves the place of the reader in the database, under its name
    ///
    /// If the reader has no place to save, the function does not connect to
    /// the database, and the saved place stays as it is. After an error, the
    /// reader keeps the place to save, so a later call saves it.
    async fn acknowledge(&mut self) -> Result<(), AcknowledgeEventsError> {
        let Some(position) = self.unacknowledged else {
            return Ok(());
        };

        sqlx::query(SAVE_POSITION)
            .bind(self.name.get())
            .bind(position)
            .execute(&self.pool)
            .await
            .map_err(database::acknowledge_error)?;
        self.unacknowledged = None;

        Ok(())
    }

    /// Returns the next event of the store, or `None` when no event is left
    ///
    /// The first call also reads the place that is saved under the name. If
    /// no event is left, the function returns `None`. After an error, the
    /// reader keeps its place.
    async fn next(&mut self) -> Result<Option<Event>, ReadEventError> {
        let mut position = self.position().await.map_err(database::read_error)?;

        loop {
            if self.watermark <= position {
                let watermark = sqlx::query_scalar::<_, i64>(SELECT_WATERMARK)
                    .fetch_one(&self.pool)
                    .await
                    .map_err(database::read_error)?;
                if watermark <= position {
                    return Ok(None);
                }
                self.watermark = watermark;
            }

            let next = sqlx::query_as::<_, EventRow>(SELECT_NEXT_EVENT)
                .bind(position)
                .bind(self.watermark)
                .fetch_optional(&self.pool)
                .await
                .map_err(database::read_error)?;

            let Some(row) = next else {
                position = self.watermark;
                self.position = Some(position);
                continue;
            };
            let (position, event) = row.into_position_and_event();
            self.position = Some(position);
            self.unacknowledged = Some(position);

            return Ok(Some(event));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{AcknowledgeEventsError, Event, Log, ReadEventError, Subscription};
    use indoc::indoc;
    use sqlx::PgPool;

    use super::Reader;
    use crate::database;
    use crate::{Store, migrate};

    fn acknowledge_variant(error: &AcknowledgeEventsError) -> &'static str {
        match error {
            AcknowledgeEventsError::StoreUnavailable { .. } => "store unavailable",
            AcknowledgeEventsError::StoreFailed { .. } => "store failed",
        }
    }

    fn acknowledge_sqlstate(error: &AcknowledgeEventsError) -> Option<String> {
        match error {
            AcknowledgeEventsError::StoreFailed { source } => database::sqlstate(source.as_ref()),
            AcknowledgeEventsError::StoreUnavailable { .. } => None,
        }
    }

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

    fn kind(event: Option<&Event>) -> Option<&str> {
        event.map(|event| event.kind().get())
    }

    fn kinds(events: &[Event]) -> Vec<&str> {
        events.iter().map(|event| event.kind().get()).collect()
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

    async fn acknowledge(subscription: &mut Subscription) {
        subscription
            .acknowledge()
            .await
            .expect("acknowledge should succeed");
    }

    async fn hide_table_of_subscriptions(pool: &PgPool) {
        sqlx::query("ALTER TABLE evan_subscriptions RENAME TO evan_subscriptions_hidden")
            .execute(pool)
            .await
            .expect("the table should be renamed");
    }

    async fn restore_table_of_subscriptions(pool: &PgPool) {
        sqlx::query("ALTER TABLE evan_subscriptions_hidden RENAME TO evan_subscriptions")
            .execute(pool)
            .await
            .expect("the table should be renamed");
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

    #[sqlx::test(migrations = false)]
    async fn acknowledge_after_acknowledgment_does_not_call_the_database(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        append(&log, "account.opened").await;
        let mut subscription = log.subscribe("reader");
        subscription.next().await.expect("next should succeed");
        acknowledge(&mut subscription).await;
        pool.close().await;

        let result = subscription.acknowledge().await;

        assert!(result.is_ok());
    }

    #[sqlx::test(migrations = false)]
    async fn acknowledge_after_empty_read_does_not_call_the_database(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        let mut subscription = log.subscribe("reader");
        subscription.next().await.expect("next should succeed");
        pool.close().await;

        let result = subscription.acknowledge().await;

        assert!(result.is_ok());
    }

    #[sqlx::test(migrations = false)]
    async fn acknowledge_after_empty_read_keeps_a_place_that_was_saved_later(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut stale = log.subscribe("reader");
        stale.next().await.expect("next should succeed");
        append(&log, "account.opened").await;
        let mut subscription = log.subscribe("reader");
        subscription.next().await.expect("next should succeed");
        acknowledge(&mut subscription).await;

        acknowledge(&mut stale).await;
        let events = remaining(&mut log.subscribe("reader")).await;

        assert_eq!(events, []);
    }

    #[sqlx::test(migrations = false)]
    async fn acknowledge_after_error_saves_the_place(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        append(&log, "account.opened").await;
        append(&log, "account.closed").await;
        let mut subscription = log.subscribe("reader");
        subscription.next().await.expect("next should succeed");
        hide_table_of_subscriptions(&pool).await;
        subscription
            .acknowledge()
            .await
            .expect_err("acknowledge should fail");
        restore_table_of_subscriptions(&pool).await;

        acknowledge(&mut subscription).await;
        let events = remaining(&mut log.subscribe("reader")).await;

        assert_eq!(kinds(&events), ["account.closed"]);
    }

    #[sqlx::test(migrations = false)]
    async fn acknowledge_after_next_lets_a_later_store_continue_after_the_event(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        append(&log, "account.opened").await;
        append(&log, "account.closed").await;
        let mut subscription = log.subscribe("reader");
        subscription.next().await.expect("next should succeed");

        acknowledge(&mut subscription).await;
        let later = Log::new(Store::new(pool));
        let events = remaining(&mut later.subscribe("reader")).await;

        assert_eq!(kinds(&events), ["account.closed"]);
    }

    #[sqlx::test(migrations = false)]
    async fn acknowledge_before_next_keeps_the_saved_place(pool: PgPool) {
        let log = migrated_log(pool).await;
        append(&log, "account.opened").await;
        append(&log, "account.closed").await;
        let mut subscription = log.subscribe("reader");
        subscription.next().await.expect("next should succeed");
        acknowledge(&mut subscription).await;

        acknowledge(&mut log.subscribe("reader")).await;
        let events = remaining(&mut log.subscribe("reader")).await;

        assert_eq!(kinds(&events), ["account.closed"]);
    }

    #[sqlx::test(migrations = false)]
    async fn acknowledge_on_one_name_keeps_the_place_of_another_name(pool: PgPool) {
        let log = migrated_log(pool).await;
        append(&log, "account.opened").await;
        let mut subscription = log.subscribe("first");
        subscription.next().await.expect("next should succeed");

        acknowledge(&mut subscription).await;
        let events = remaining(&mut log.subscribe("second")).await;

        assert_eq!(kinds(&events), ["account.opened"]);
    }

    #[sqlx::test(migrations = false)]
    async fn acknowledge_with_closed_pool_returns_store_unavailable(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        append(&log, "account.opened").await;
        let mut subscription = log.subscribe("reader");
        subscription.next().await.expect("next should succeed");
        pool.close().await;

        let error = subscription
            .acknowledge()
            .await
            .expect_err("acknowledge should fail");

        assert_eq!(acknowledge_variant(&error), "store unavailable");
    }

    #[sqlx::test(migrations = false)]
    async fn acknowledge_without_table_returns_the_sqlstate_of_the_missing_table(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        append(&log, "account.opened").await;
        let mut subscription = log.subscribe("reader");
        subscription.next().await.expect("next should succeed");
        hide_table_of_subscriptions(&pool).await;

        let error = subscription
            .acknowledge()
            .await
            .expect_err("acknowledge should fail");

        assert_eq!(acknowledge_sqlstate(&error).as_deref(), Some("42P01"));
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
        let mut subscription = log.subscribe("reader");
        append(&log, "account.opened").await;
        remaining(&mut subscription).await;

        append(&log, "account.closed").await;
        let next = subscription.next().await.expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.closed"));
    }

    #[sqlx::test(migrations = false)]
    async fn next_after_caught_up_returns_none(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut subscription = log.subscribe("reader");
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
        let mut subscription = log.subscribe("reader");
        subscription.next().await.expect("next should succeed");
        hide_table(&pool).await;
        subscription.next().await.expect_err("next should fail");
        restore_table(&pool).await;

        let next = subscription.next().await.expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.closed"));
    }

    #[sqlx::test(migrations = false)]
    async fn next_after_rolled_back_append_skips_the_gap(pool: PgPool) {
        let log = migrated_log(pool.clone()).await;
        append(&log, "account.opened").await;
        let mut transaction = pool.begin().await.expect("the transaction should begin");
        sqlx::query(indoc! {"
            INSERT INTO evan_events (id, kind, tags, payload)
            VALUES (gen_random_uuid(), 'account.lost', '{}', '')
        "})
        .execute(&mut *transaction)
        .await
        .expect("the insert should succeed");
        transaction
            .rollback()
            .await
            .expect("the rollback should succeed");
        append(&log, "account.closed").await;

        let events = remaining(&mut log.subscribe("reader")).await;

        assert_eq!(kinds(&events), ["account.opened", "account.closed"]);
    }

    #[sqlx::test(migrations = false)]
    async fn next_on_empty_log_returns_none(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut subscription = log.subscribe("reader");

        let next = subscription.next().await.expect("next should succeed");

        assert_eq!(next, None);
    }

    #[sqlx::test(migrations = false)]
    async fn next_on_second_subscription_returns_events_that_the_first_returned(pool: PgPool) {
        let log = migrated_log(pool).await;
        append(&log, "account.opened").await;
        append(&log, "account.closed").await;
        let mut first = log.subscribe("first");
        let mut second = log.subscribe("second");
        remaining(&mut first).await;

        let events = remaining(&mut second).await;

        assert_eq!(kinds(&events), ["account.opened", "account.closed"]);
    }

    #[sqlx::test(migrations = false)]
    async fn next_on_subscription_created_before_append_returns_the_event(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut subscription = log.subscribe("reader");

        append(&log, "account.opened").await;
        let next = subscription.next().await.expect("next should succeed");

        assert_eq!(kind(next.as_ref()), Some("account.opened"));
    }

    #[sqlx::test(migrations = false)]
    async fn next_on_subscription_without_acknowledgment_returns_the_events_again(pool: PgPool) {
        let log = migrated_log(pool).await;
        append(&log, "account.opened").await;
        append(&log, "account.closed").await;
        remaining(&mut log.subscribe("reader")).await;

        let events = remaining(&mut log.subscribe("reader")).await;

        assert_eq!(kinds(&events), ["account.opened", "account.closed"]);
    }

    #[sqlx::test(migrations = false)]
    async fn next_returns_each_event_once(pool: PgPool) {
        let log = migrated_log(pool).await;
        let mut subscription = log.subscribe("reader");
        append(&log, "account.opened").await;
        subscription.next().await.expect("next should succeed");

        append(&log, "account.renamed").await;
        append(&log, "account.closed").await;
        let events = remaining(&mut subscription).await;

        assert_eq!(kinds(&events), ["account.renamed", "account.closed"]);
    }

    #[sqlx::test(migrations = false)]
    async fn next_returns_events_in_the_order_of_recording(pool: PgPool) {
        let log = migrated_log(pool).await;
        append(&log, "account.opened").await;
        append(&log, "account.renamed").await;
        append(&log, "account.closed").await;
        let mut subscription = log.subscribe("reader");

        let events = remaining(&mut subscription).await;

        assert_eq!(
            kinds(&events),
            ["account.opened", "account.renamed", "account.closed"]
        );
    }

    #[sqlx::test(migrations = false)]
    async fn next_with_closed_pool_returns_store_unavailable(pool: PgPool) {
        let mut subscription = Log::new(Store::new(pool.clone())).subscribe("reader");
        pool.close().await;

        let error = subscription.next().await.expect_err("next should fail");

        assert_eq!(variant(&error), "store unavailable");
    }

    #[sqlx::test(migrations = false)]
    async fn next_without_schema_returns_the_sqlstate_of_the_missing_table(pool: PgPool) {
        let log = Log::new(Store::new(pool));
        let mut subscription = log.subscribe("reader");

        let error = subscription.next().await.expect_err("next should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("42P01"));
    }
}
