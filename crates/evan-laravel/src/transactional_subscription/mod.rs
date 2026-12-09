//! The subscription that advances in a transaction of the application
//!
//! A projection writes its rows and moves its place in the same
//! transaction. If the transaction rolls back, the place goes back too, and
//! the projection reads the same event again.

mod advance_subscription_error;

use bon::Builder;
use evan::{Query, RecordedEvent, SubscriptionName};
use indoc::indoc;
use laravel::Result;
use laravel::db::Transaction;

pub use self::advance_subscription_error::AdvanceSubscriptionError;
use crate::condition;
use crate::event_row::{EventRow, event_columns};
use crate::statement::Statement;

/// The statement that creates the place of a subscription at the start of
/// the log
const CREATE_PLACE: &str = indoc! {"
    INSERT INTO evan_subscriptions (name, position)
    VALUES ($1, 0)
    ON CONFLICT (name) DO NOTHING
"};

/// The statement that reads and locks the place of a subscription
const LOCK_PLACE: &str = indoc! {"
    SELECT position
    FROM evan_subscriptions
    WHERE name = $1
    FOR UPDATE
"};

/// The statement that moves the place of a subscription
const MOVE_PLACE: &str = indoc! {"
    UPDATE evan_subscriptions
    SET position = $2
    WHERE name = $1
"};

/// A subscription to the events that a query selects, which moves its place
/// in a transaction of the application
///
/// Each call to [`advance`] returns the next selected event after the place,
/// and it moves the place to that event. The new place commits with the
/// transaction. If the transaction rolls back, the place goes back too.
///
/// The call locks the row of the place until the transaction ends. Thus two
/// processes that advance the same subscription take turns, and each event
/// goes to one of them. A process that advances a different subscription
/// does not wait.
///
/// The subscription keeps its place in the table `evan_subscriptions`, as
/// the reader of [`Store`] does. Thus do not use the same name for a
/// subscription of this type and for a reader of a store.
///
/// [`advance`]: TransactionalSubscription::advance
/// [`Store`]: crate::Store
///
/// # Examples
///
/// ```no_run
/// use evan::{Kind, Query, QueryItem};
/// use evan_laravel::TransactionalSubscription;
/// use laravel::db::Connection;
///
/// async fn project(connection: &Connection) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
///     let subscription = TransactionalSubscription::builder()
///         .name("accounts")
///         .query(Query::any_of([QueryItem::builder()
///             .kinds([Kind::new("account.opened")])
///             .build()]))
///         .build();
///
///     let mut transaction = connection.begin().await?;
///     while let Some(event) = subscription.advance(&mut transaction).await? {
///         let _ = event;
///     }
///     transaction.commit().await?;
///     Ok(())
/// }
/// ```
#[derive(Clone, Eq, PartialEq, Debug, Builder)]
pub struct TransactionalSubscription {
    /// The name under which the place of the subscription is saved
    #[builder(into)]
    name: SubscriptionName,

    /// The query that selects the events of the subscription
    query: Query,
}

impl TransactionalSubscription {
    /// Returns the next selected event after the place, and moves the place
    /// to it in the transaction
    ///
    /// The first call for a name creates its place at the start of the log.
    /// The call skips each event that the query does not select. Returns
    /// `None` if the log holds no selected event after the place. The place
    /// then does not move.
    ///
    /// # Errors
    ///
    /// Returns [`AdvanceSubscriptionError::StoreUnavailable`] if the database
    /// cannot be reached. Returns [`AdvanceSubscriptionError::StoreFailed`]
    /// for each other fault. An error never moves the place.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use evan::RecordedEvent;
    /// use evan_laravel::{AdvanceSubscriptionError, TransactionalSubscription};
    /// use laravel::db::Transaction;
    ///
    /// async fn next(
    ///     transaction: &mut Transaction<'_>,
    ///     subscription: &TransactionalSubscription,
    /// ) -> Result<Option<RecordedEvent>, AdvanceSubscriptionError> {
    ///     subscription.advance(transaction).await
    /// }
    /// ```
    pub async fn advance(
        &self,
        transaction: &mut Transaction<'_>,
    ) -> Result<Option<RecordedEvent>, AdvanceSubscriptionError> {
        self.take_next_event(transaction)
            .await
            .map_err(AdvanceSubscriptionError::from_driver)
    }

    /// Returns the next selected event, and moves the place to it
    ///
    /// # Errors
    ///
    /// Returns the error of the database if a statement fails.
    async fn take_next_event(
        &self,
        transaction: &mut Transaction<'_>,
    ) -> Result<Option<RecordedEvent>> {
        let place = lock_place(transaction, &self.name).await?;
        let Some(row) = self.next_event(transaction, place).await? else {
            return Ok(None);
        };

        let (position, event) = row.into_position_and_event();
        move_place(transaction, &self.name, position).await?;

        Ok(Some(event))
    }

    /// Returns the first selected event after a position
    ///
    /// # Errors
    ///
    /// Returns the error of the database if the statement fails.
    async fn next_event(
        &self,
        transaction: &mut Transaction<'_>,
        position: i64,
    ) -> Result<Option<EventRow>> {
        self.select_next_event(position)
            .in_transaction(transaction)
            .select_one_as::<EventRow>()
            .await
    }

    /// Returns the statement that reads the first selected event after a
    /// position
    fn select_next_event(&self, position: i64) -> Statement {
        let mut statement = Statement::new(concat!(
            "SELECT ",
            event_columns!(),
            " FROM evan_events WHERE position > "
        ));
        statement.push_bind(position).push(" AND ");
        condition::push_selected(&mut statement, &self.query);
        statement.push(" ORDER BY position LIMIT 1");

        statement
    }
}

/// Returns the place of a subscription, and locks its row until the
/// transaction ends
///
/// The function creates the place at the start of the log if it does not
/// exist.
///
/// # Errors
///
/// Returns the error of the database if a statement fails.
async fn lock_place(transaction: &mut Transaction<'_>, name: &SubscriptionName) -> Result<i64> {
    transaction
        .query(CREATE_PLACE)
        .bind(name.get())
        .statement()
        .await?;
    let place = transaction
        .query(LOCK_PLACE)
        .bind(name.get())
        .scalar::<i64>()
        .await?;

    Ok(place.unwrap_or(0))
}

/// Moves the place of a subscription to a position
///
/// # Errors
///
/// Returns the error of the database if the statement fails.
async fn move_place(
    transaction: &mut Transaction<'_>,
    name: &SubscriptionName,
    position: i64,
) -> Result<()> {
    transaction
        .query(MOVE_PLACE)
        .bind(name.get())
        .bind(position)
        .statement()
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::{Event, Kind, Query, QueryItem};

    use super::TransactionalSubscription;
    use crate::append_in_transaction;
    use crate::testing::{TestDatabase, event};

    fn accounts() -> TransactionalSubscription {
        TransactionalSubscription::builder()
            .name("accounts")
            .query(Query::any_of([QueryItem::builder()
                .kinds([Kind::new("account.opened")])
                .build()]))
            .build()
    }

    async fn record(database: &TestDatabase, events: Vec<Event>) {
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        for event in events {
            append_in_transaction(&mut transaction, event)
                .await
                .expect("the append should succeed");
        }
        transaction
            .commit()
            .await
            .expect("the transaction should commit");
    }

    #[tokio::test]
    async fn advance_after_rollback_returns_the_same_event() {
        let database = TestDatabase::new().await;
        let opened = event("account.opened", &[]);
        record(&database, vec![opened.clone()]).await;
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        accounts()
            .advance(&mut transaction)
            .await
            .expect("the advance should succeed");
        transaction
            .rollback()
            .await
            .expect("the transaction should roll back");
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");

        let next = accounts()
            .advance(&mut transaction)
            .await
            .expect("the advance should succeed")
            .expect("the subscription should return the event again");

        assert_eq!(next.into_event(), opened);
    }

    #[tokio::test]
    async fn advance_at_the_end_returns_none() {
        let database = TestDatabase::new().await;
        record(&database, vec![event("account.opened", &[])]).await;
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        accounts()
            .advance(&mut transaction)
            .await
            .expect("the first advance should succeed");

        let next = accounts()
            .advance(&mut transaction)
            .await
            .expect("the second advance should succeed");

        assert_eq!(next, None);
    }

    #[tokio::test]
    async fn advance_with_unselected_event_skips_it() {
        let database = TestDatabase::new().await;
        let opened = event("account.opened", &[]);
        record(
            &database,
            vec![event("account.renamed", &[]), opened.clone()],
        )
        .await;
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");

        let next = accounts()
            .advance(&mut transaction)
            .await
            .expect("the advance should succeed")
            .expect("the subscription should return an event");

        assert_eq!(next.into_event(), opened);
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
