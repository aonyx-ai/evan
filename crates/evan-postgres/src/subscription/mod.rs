//! A reader that pulls the events of a log in PostgreSQL

mod read_event_error;

use evan::Event;
use sqlx::{PgPool, Row};

pub use self::read_event_error::ReadEventError;
use crate::store_fault::StoreFault;

/// The statement that reads the first event after a position
///
/// A rolled-back append leaves a gap in the positions. The statement asks for
/// the next higher position and not for the position plus one, so a gap does
/// not stop the subscription.
const SELECT_NEXT_EVENT: &str = "SELECT position, kind, payload FROM evan_events WHERE position > \
                                 $1 ORDER BY position LIMIT 1";

/// A reader that returns the events of a [`Log`] in the order of recording
///
/// [`Log::subscribe`] creates a subscription at the beginning of the log.
/// Each call to [`next`] returns the next event, until the subscription has
/// returned all events of the log. The subscription keeps its place in the log
/// privately, and it returns each event one time. Each subscription has its
/// own place, so two subscriptions do not change each other.
///
/// A subscription keeps the place only in the memory of the process. When the
/// subscription is dropped, the place is lost, and a new subscription starts
/// at the beginning of the log again.
///
/// Each call to [`next`] takes a connection from the pool for one statement.
/// The subscription holds no connection between two calls.
///
/// [`Log`]: crate::Log
/// [`Log::subscribe`]: crate::Log::subscribe
/// [`next`]: Subscription::next
///
/// # Examples
///
/// ```
/// use evan::Event;
/// use evan_postgres::Log;
///
/// # async fn example(log: Log) -> Result<(), Box<dyn std::error::Error>> {
/// log.append(Event::builder().kind("account.opened").payload(b"{}").build())
///     .await?;
/// log.append(Event::builder().kind("account.closed").payload(b"{}").build())
///     .await?;
///
/// let mut subscription = log.subscribe();
/// let mut kinds = Vec::new();
/// while let Some(event) = subscription.next().await? {
///     kinds.push(event.kind().get().to_owned());
/// }
///
/// assert_eq!(kinds, ["account.opened", "account.closed"]);
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Subscription {
    /// The pool of connections to the database that holds the events
    pool: PgPool,

    /// The position of the event that the subscription returned last
    ///
    /// The value is a column of the table of events. Positions start at 1, so
    /// the value 0 is before the first event.
    position: i64,
}

impl Subscription {
    /// Creates a subscription at the beginning of the log in a pool
    pub(crate) fn new(pool: PgPool) -> Self {
        Self { pool, position: 0 }
    }

    /// Returns the next event of the log, or `None` when no event is left
    ///
    /// `None` does not mean that the subscription is finished. It means that
    /// the subscription has returned every event that the log holds now. If
    /// the log records more events after that, a later call returns them.
    /// This is different from [`Iterator::next`], where `None` usually means
    /// the end.
    ///
    /// The function does not wait for new events. If no event is left, it
    /// returns `None` after one statement. To read events that come later,
    /// call the function again later.
    ///
    /// # Errors
    ///
    /// Returns a [`ReadEventError`] if the database cannot be reached, if the
    /// schema does not exist, or if the database rejects the statement. The
    /// subscription then keeps its place, so the next call reads the same
    /// event again.
    ///
    /// # Examples
    ///
    /// ```
    /// use evan::Event;
    /// use evan_postgres::Log;
    ///
    /// # async fn example(log: Log) -> Result<(), Box<dyn std::error::Error>> {
    /// let mut subscription = log.subscribe();
    ///
    /// assert_eq!(subscription.next().await?, None);
    ///
    /// let event = Event::builder().kind("account.opened").payload(b"{}").build();
    /// log.append(event.clone()).await?;
    ///
    /// assert_eq!(subscription.next().await?, Some(event));
    /// # Ok(())
    /// # }
    /// ```
    pub async fn next(&mut self) -> Result<Option<Event>, ReadEventError> {
        let next = self
            .fetch_next()
            .await
            .map_err(StoreFault::classify)
            .map_err(ReadEventError::from_fault)?;

        let Some((position, event)) = next else {
            return Ok(None);
        };
        self.position = position;

        Ok(Some(event))
    }

    /// Reads the first event after the place of the subscription
    ///
    /// The function does not change the place. It returns the position of the
    /// event with the event, so the caller moves the place only after a
    /// successful read.
    ///
    /// # Errors
    ///
    /// Returns the error of the driver if the statement fails, or if a column
    /// of the row cannot be decoded.
    async fn fetch_next(&self) -> Result<Option<(i64, Event)>, sqlx::Error> {
        let row = sqlx::query(SELECT_NEXT_EVENT)
            .bind(self.position)
            .fetch_optional(&self.pool)
            .await?;

        let Some(row) = row else {
            return Ok(None);
        };
        let position: i64 = row.try_get("position")?;
        let kind: String = row.try_get("kind")?;
        let payload: Vec<u8> = row.try_get("payload")?;

        Ok(Some((
            position,
            Event::builder().kind(kind).payload(payload).build(),
        )))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::Event;
    use sqlx::PgPool;

    use super::{ReadEventError, Subscription};
    use crate::{Log, migrate};

    fn event(kind: &str) -> Event {
        Event::builder().kind(kind).payload(Vec::new()).build()
    }

    fn variant(error: &ReadEventError) -> &'static str {
        match error {
            ReadEventError::StoreUnavailable { .. } => "store unavailable",
            ReadEventError::SchemaMissing { .. } => "schema missing",
            ReadEventError::StatementRejected { .. } => "statement rejected",
            ReadEventError::StoreFailed { .. } => "store failed",
        }
    }

    async fn migrated_log(pool: PgPool) -> Log {
        migrate(&pool).await.expect("migrate should succeed");

        Log::new(pool)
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

        assert_send::<Subscription>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Subscription>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Subscription>();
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
    async fn next_without_schema_returns_schema_missing(pool: PgPool) {
        let log = Log::new(pool);
        let mut subscription = log.subscribe();

        let error = subscription.next().await.expect_err("next should fail");

        assert_eq!(variant(&error), "schema missing");
    }
}
