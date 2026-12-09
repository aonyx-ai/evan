//! The selection of events in a transaction of the application
//!
//! A decision often depends on what earlier events contain, such as the
//! balance of an account. The application reads these events with
//! [`select_in_transaction`], decides with them, and records its event
//! through [`TransactionalSelection::append`] in the same transaction. The
//! append refuses the event if the log got a selected event after the read.

use evan::{AppendEventError, AppendOutcome, Event, Query, RecordedEvent, SelectEventsError};
use getset::Getters;
use laravel::db::Transaction;

use crate::database;
use crate::guard;
use crate::transactional_append::require_read_committed;

/// The events that a query selected in a transaction, with the guard of
/// their append
///
/// The selection remembers the last position of the log at its read. Its
/// append records an event only if the log holds no selected event after
/// that position. Thus a decision that the application made with the events
/// stays true until the commit.
///
/// The selection holds no lock between the read and the append. A different
/// transaction can record a selected event in that time. The append then
/// returns [`AppendOutcome::SelectionOutdated`], and the application reads
/// the events again and decides again.
///
/// # Examples
///
/// ```no_run
/// use evan::{AppendOutcome, Event, Kind, Query, QueryItem, Tag};
/// use evan_laravel::select_in_transaction;
/// use laravel::db::Connection;
///
/// async fn withdraw(connection: &Connection) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
///     let account = Query::any_of([QueryItem::builder()
///         .kinds([Kind::new("money.deposited"), Kind::new("money.withdrawn")])
///         .tags([Tag::new("account:42")])
///         .build()]);
///
///     let mut transaction = connection.begin().await?;
///     let selection = select_in_transaction(&mut transaction, &account).await?;
///     if selection.events().is_empty() {
///         transaction.rollback().await?;
///         return Ok(());
///     }
///
///     let withdrawn = Event::builder()
///         .kind("money.withdrawn")
///         .tags([Tag::new("account:42")])
///         .payload(br#"{"amount":10}"#)
///         .build();
///     match selection.append(&mut transaction, withdrawn).await? {
///         AppendOutcome::Recorded => transaction.commit().await?,
///         AppendOutcome::SelectionOutdated => transaction.rollback().await?,
///     }
///     Ok(())
/// }
/// ```
#[derive(Debug, Getters)]
pub struct TransactionalSelection {
    /// The selected events in the order of the log
    #[getset(get = "pub")]
    events: Vec<RecordedEvent>,

    /// The query that selected the events
    query: Query,

    /// The last position of the log at the read
    position: i64,
}

impl TransactionalSelection {
    /// Records an event in the transaction, unless the log holds a selected
    /// event after the read
    ///
    /// The append takes the lock of the log, and the lock stays until the
    /// transaction ends. It leaves the commit to the caller. Use the same
    /// transaction as for the read. In a different transaction, the check
    /// does not see the events of the read transaction that did not commit.
    ///
    /// If the log already holds an event with the same id, the append
    /// returns [`AppendOutcome::Recorded`].
    ///
    /// The transaction must have the isolation level `READ COMMITTED`. The
    /// function [`append_in_transaction_unless_selected`] gives the reason.
    ///
    /// [`append_in_transaction_unless_selected`]: crate::append_in_transaction_unless_selected()
    ///
    /// # Errors
    ///
    /// Returns [`AppendEventError::StoreUnavailable`] if the database cannot
    /// be reached. Returns [`AppendEventError::StoreFailed`] for each other
    /// fault, and for a different isolation level.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use evan::{AppendEventError, AppendOutcome, Event};
    /// use evan_laravel::TransactionalSelection;
    /// use laravel::db::Transaction;
    ///
    /// async fn close(
    ///     transaction: &mut Transaction<'_>,
    ///     selection: &TransactionalSelection,
    /// ) -> Result<AppendOutcome, AppendEventError> {
    ///     let closed = Event::builder()
    ///         .kind("account.closed")
    ///         .payload(b"{}")
    ///         .build();
    ///     selection.append(transaction, closed).await
    /// }
    /// ```
    pub async fn append(
        &self,
        transaction: &mut Transaction<'_>,
        event: Event,
    ) -> Result<AppendOutcome, AppendEventError> {
        require_read_committed(transaction).await?;

        guard::record_unless_selected(transaction, &event, &self.query, self.position)
            .await
            .map_err(database::append_error)
    }
}

/// Reads the events that a query selects, in a transaction of the
/// application
///
/// The function reads the log as the transaction sees it, and it does not
/// take the lock of the log. Decide with the events of the selection, and
/// record the event of the decision with [`TransactionalSelection::append`]
/// in the same transaction.
///
/// # Errors
///
/// Returns [`SelectEventsError::StoreUnavailable`] if the database cannot be
/// reached. Returns [`SelectEventsError::StoreFailed`] for each other fault.
/// The source is then the error of Laravel.
///
/// # Examples
///
/// ```no_run
/// use evan::{Kind, Query, QueryItem, SelectEventsError};
/// use evan_laravel::select_in_transaction;
/// use laravel::db::Transaction;
///
/// async fn count(transaction: &mut Transaction<'_>) -> Result<usize, SelectEventsError> {
///     let opened = Query::any_of([QueryItem::builder()
///         .kinds([Kind::new("account.opened")])
///         .build()]);
///     let selection = select_in_transaction(transaction, &opened).await?;
///     Ok(selection.events().len())
/// }
/// ```
pub async fn select_in_transaction(
    transaction: &mut Transaction<'_>,
    query: &Query,
) -> Result<TransactionalSelection, SelectEventsError> {
    let (events, position) = guard::read_selection(transaction, query)
        .await
        .map_err(database::select_error)?;

    Ok(TransactionalSelection {
        events,
        query: query.clone(),
        position,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use evan::AppendOutcome;

    use super::{TransactionalSelection, select_in_transaction};
    use crate::append_in_transaction;
    use crate::testing::{TestDatabase, event, query};

    #[tokio::test]
    async fn append_after_selected_event_of_other_transaction_returns_selection_outdated() {
        let database = TestDatabase::new().await;
        let account = query("money.deposited", &["account:42"]);
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        let selection = select_in_transaction(&mut transaction, &account)
            .await
            .expect("the selection should succeed");
        let mut other = database
            .connection()
            .begin()
            .await
            .expect("the other transaction should begin");
        append_in_transaction(&mut other, event("money.deposited", &["account:42"]))
            .await
            .expect("the other append should succeed");
        other
            .commit()
            .await
            .expect("the other transaction should commit");

        let outcome = selection
            .append(&mut transaction, event("money.withdrawn", &["account:42"]))
            .await
            .expect("the guarded append should succeed");

        assert_eq!(outcome, AppendOutcome::SelectionOutdated);
    }

    #[tokio::test]
    async fn append_without_new_selected_event_returns_recorded() {
        let database = TestDatabase::new().await;
        let account = query("money.deposited", &["account:42"]);
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        append_in_transaction(&mut transaction, event("money.deposited", &["account:42"]))
            .await
            .expect("the append should succeed");
        let selection = select_in_transaction(&mut transaction, &account)
            .await
            .expect("the selection should succeed");

        let outcome = selection
            .append(&mut transaction, event("money.withdrawn", &["account:42"]))
            .await
            .expect("the guarded append should succeed");

        assert_eq!(outcome, AppendOutcome::Recorded);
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

    #[tokio::test]
    async fn select_in_transaction_with_uncommitted_event_returns_it() {
        let database = TestDatabase::new().await;
        let mut transaction = database
            .connection()
            .begin()
            .await
            .expect("the transaction should begin");
        append_in_transaction(&mut transaction, event("money.deposited", &["account:42"]))
            .await
            .expect("the append should succeed");

        let selection =
            select_in_transaction(&mut transaction, &query("money.deposited", &["account:42"]))
                .await
                .expect("the selection should succeed");

        assert_eq!(selection.events().len(), 1);
    }
}
