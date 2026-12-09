//! The appends in a transaction of the application
//!
//! A function of this module records an event in a Laravel transaction that
//! the application opened. The event then commits with the rows of the
//! application, or it rolls back with them. The function never commits.

mod conditional_append_outcome;
mod require_read_committed_error;

use evan::{AppendEventError, AppendOutcome, Event, Query};
use laravel::db::Transaction;

pub use self::conditional_append_outcome::ConditionalAppendOutcome;
use self::require_read_committed_error::RequireReadCommittedError;
use crate::database;
use crate::guard;
use crate::store;

/// The statement that reads the isolation level of the transaction
const SELECT_ISOLATION_LEVEL: &str = "SELECT current_setting('transaction_isolation')";

/// The isolation level that a check of the log needs, as PostgreSQL shows it
const READ_COMMITTED: &str = "read committed";

/// Records an event in a transaction of the application
///
/// The function inserts the event and leaves the commit to the caller. The
/// log holds the event only after the transaction commits. If the
/// transaction rolls back, the log does not hold it.
///
/// The function takes the lock of the log, and the lock stays until the
/// transaction ends. Each other append waits for the lock. Thus end the
/// transaction soon. The lock puts the appends in the order of their
/// commits, so a subscription never skips an event that commits late.
///
/// If the log already holds an event with the same id, the function records
/// nothing and returns `Ok`. Thus the application can make the same call
/// again after an error, with a clone of the same event.
///
/// The transaction can be a savepoint. The lock and the event then stay
/// until the outer transaction ends.
///
/// # Errors
///
/// Returns [`AppendEventError::StoreUnavailable`] if the database cannot be
/// reached. Returns [`AppendEventError::StoreFailed`] for each other fault.
/// The source is then the error of Laravel.
///
/// If PostgreSQL rejected a statement in a transaction, it rejects each
/// later statement of that transaction. Roll the transaction back before you
/// use the connection again.
///
/// # Examples
///
/// ```no_run
/// use evan::Event;
/// use evan_laravel::append_in_transaction;
/// use laravel::db::Connection;
///
/// async fn open_account(connection: &Connection) -> laravel::Result<()> {
///     let opened = Event::builder()
///         .kind("account.opened")
///         .payload(br#"{"owner":"Ada"}"#)
///         .build();
///     let mut transaction = connection.begin().await?;
///     transaction
///         .query("INSERT INTO accounts (owner) VALUES ('Ada')")
///         .insert()
///         .await?;
///     append_in_transaction(&mut transaction, opened).await?;
///     transaction.commit().await
/// }
/// ```
pub async fn append_in_transaction(
    transaction: &mut Transaction<'_>,
    event: Event,
) -> Result<(), AppendEventError> {
    store::record_under_lock(transaction, &event)
        .await
        .map_err(database::append_error)
}

/// Records an event in a transaction of the application, unless the log
/// holds an event that a query selects
///
/// The function is [`append_in_transaction`] with a condition, and it also
/// leaves the commit to the caller. It takes the lock of the log, and then
/// it looks for an event that the query selects. If the log holds one, the
/// function records nothing and returns
/// [`ConditionalAppendOutcome::Refused`]. If not, it records the event.
///
/// The lock stays from the check until the transaction ends. Thus no other
/// append can record a selected event between the check and the commit. If
/// two transactions make the same call at the same time, the log records one
/// event and refuses the other.
///
/// Use the function for a fact that the log must hold only one time, such as
/// the claim of a username. Give a query that selects the event of the call.
/// If the query does not select it, a later call finds no event and records
/// a second one. A query without items selects no event, and an item without
/// kinds selects no event. The function then always records the event.
///
/// The check applies to each event of the log, also to an event that the
/// same transaction recorded before the call.
///
/// The function cannot guard a decision that depends on what the selected
/// events contain. For such a decision, read the events with
/// [`select_in_transaction`].
///
/// If the log already holds an event with the same id, the function returns
/// [`ConditionalAppendOutcome::Recorded`], also when the query selects that
/// event. Thus the application can make the same call again after an error,
/// with a clone of the same event. Build the event one time, before the
/// first attempt. A second attempt with a new event has a new id, and the
/// function then refuses it if the first attempt committed.
///
/// # Isolation Level
///
/// The transaction must have the isolation level `READ COMMITTED`, which is
/// the default of PostgreSQL. At a stricter level, the check does not see an
/// event that a different transaction committed after this transaction
/// started to read. The function reads the level before it takes the lock.
/// For a different level, it returns an error and records nothing.
///
/// # Errors
///
/// Returns [`AppendEventError::StoreUnavailable`] if the database cannot be
/// reached. Returns [`AppendEventError::StoreFailed`] for each other fault.
/// The source is then the error of Laravel.
///
/// Returns [`AppendEventError::StoreFailed`] also if the transaction has a
/// different isolation level than `READ COMMITTED`. The source then states
/// the level. The transaction stays usable.
///
/// [`select_in_transaction`]: crate::select_in_transaction()
///
/// # Examples
///
/// ```no_run
/// use evan::{Event, Kind, Query, QueryItem, Tag};
/// use evan_laravel::{ConditionalAppendOutcome, append_in_transaction_unless_selected};
/// use laravel::db::Connection;
///
/// async fn claim(connection: &Connection) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
///     let claim = Query::any_of([QueryItem::builder()
///         .kinds([Kind::new("username.claimed")])
///         .tags([Tag::new("username:ada")])
///         .build()]);
///     let event = Event::builder()
///         .kind("username.claimed")
///         .tags([Tag::new("username:ada")])
///         .payload(br#"{"user":123}"#)
///         .build();
///
///     let mut transaction = connection.begin().await?;
///     match append_in_transaction_unless_selected(&mut transaction, event, &claim).await? {
///         ConditionalAppendOutcome::Recorded => transaction.commit().await?,
///         ConditionalAppendOutcome::Refused => transaction.rollback().await?,
///     }
///     Ok(())
/// }
/// ```
pub async fn append_in_transaction_unless_selected(
    transaction: &mut Transaction<'_>,
    event: Event,
    query: &Query,
) -> Result<ConditionalAppendOutcome, AppendEventError> {
    require_read_committed(transaction).await?;
    let outcome =
        guard::record_unless_selected(transaction, &event, query, guard::BEFORE_FIRST_EVENT)
            .await
            .map_err(database::append_error)?;

    match outcome {
        AppendOutcome::Recorded => Ok(ConditionalAppendOutcome::Recorded),
        AppendOutcome::SelectionOutdated => Ok(ConditionalAppendOutcome::Refused),
    }
}

/// Makes sure that the transaction has the isolation level `READ COMMITTED`
///
/// # Errors
///
/// Returns the error of an append with the error of Laravel as its source
/// if the statement fails. Returns [`AppendEventError::StoreFailed`] with a
/// [`RequireReadCommittedError`] as its source for a different level.
pub(crate) async fn require_read_committed(
    transaction: &mut Transaction<'_>,
) -> Result<(), AppendEventError> {
    let level = transaction
        .query(SELECT_ISOLATION_LEVEL)
        .scalar::<String>()
        .await
        .map_err(database::append_error)?
        .unwrap_or_default();
    if level == READ_COMMITTED {
        return Ok(());
    }

    Err(AppendEventError::StoreFailed {
        source: Box::new(RequireReadCommittedError::UnsupportedLevel { level }),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::time::Duration;

    use evan::AppendEventError;

    use super::{
        ConditionalAppendOutcome, append_in_transaction, append_in_transaction_unless_selected,
    };
    use crate::testing::{TestDatabase, event, query};

    #[tokio::test]
    async fn append_in_transaction_unless_selected_with_concurrent_claim_returns_refused() {
        let database = TestDatabase::new().await;
        let claim = query("username.claimed", &["username:ada"]);
        let mut first = database
            .connection()
            .begin()
            .await
            .expect("the first transaction should begin");
        let mut second = database
            .connection()
            .begin()
            .await
            .expect("the second transaction should begin");
        append_in_transaction(&mut first, event("username.claimed", &["username:ada"]))
            .await
            .expect("the first claim should succeed");

        let (outcome, ()) = tokio::join!(
            append_in_transaction_unless_selected(
                &mut second,
                event("username.claimed", &["username:ada"]),
                &claim,
            ),
            async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                first
                    .commit()
                    .await
                    .expect("the first transaction should commit");
            },
        );

        assert_eq!(
            outcome.expect("the second claim should succeed"),
            ConditionalAppendOutcome::Refused
        );
    }

    #[tokio::test]
    async fn append_in_transaction_unless_selected_with_repeatable_read_returns_store_failed() {
        let database = TestDatabase::new().await;
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        transaction
            .query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .statement()
            .await
            .expect("the level should change");

        let error = append_in_transaction_unless_selected(
            &mut transaction,
            event("username.claimed", &["username:ada"]),
            &query("username.claimed", &["username:ada"]),
        )
        .await
        .expect_err("the claim should fail");

        assert!(matches!(error, AppendEventError::StoreFailed { .. }));
    }

    #[tokio::test]
    async fn append_in_transaction_unless_selected_with_selected_event_returns_refused() {
        let database = TestDatabase::new().await;
        let claim = query("username.claimed", &["username:ada"]);
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        append_in_transaction(
            &mut transaction,
            event("username.claimed", &["username:ada"]),
        )
        .await
        .expect("the append should succeed");

        let outcome = append_in_transaction_unless_selected(
            &mut transaction,
            event("username.claimed", &["username:ada"]),
            &claim,
        )
        .await
        .expect("the claim should succeed");

        assert_eq!(outcome, ConditionalAppendOutcome::Refused);
    }

    #[tokio::test]
    async fn append_in_transaction_unless_selected_without_selected_event_returns_recorded() {
        let database = TestDatabase::new().await;
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        append_in_transaction(
            &mut transaction,
            event("username.claimed", &["username:bob"]),
        )
        .await
        .expect("the append should succeed");

        let outcome = append_in_transaction_unless_selected(
            &mut transaction,
            event("username.claimed", &["username:ada"]),
            &query("username.claimed", &["username:ada"]),
        )
        .await
        .expect("the claim should succeed");

        assert_eq!(outcome, ConditionalAppendOutcome::Recorded);
    }

    #[tokio::test]
    async fn append_in_transaction_with_commit_records_the_event() {
        let database = TestDatabase::new().await;
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");

        append_in_transaction(&mut transaction, event("account.opened", &[]))
            .await
            .expect("the append should succeed");
        transaction
            .commit()
            .await
            .expect("the transaction should commit");

        assert_eq!(database.count_events().await, 1);
    }

    #[tokio::test]
    async fn append_in_transaction_with_rollback_records_nothing() {
        let database = TestDatabase::new().await;
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");

        append_in_transaction(&mut transaction, event("account.opened", &[]))
            .await
            .expect("the append should succeed");
        transaction
            .rollback()
            .await
            .expect("the transaction should roll back");

        assert_eq!(database.count_events().await, 0);
    }
}
