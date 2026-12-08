//! The appends that run in a transaction of the application
//!
//! An append of a [`Log`] opens a transaction of its own and commits it. The
//! functions of this module record an event on a connection of the caller,
//! in the transaction that the caller opened. Thus the event is saved
//! together with the other changes of that transaction, or not at all.
//!
//! Each function takes the lock of the log, as each other append does.
//! PostgreSQL holds the lock until the transaction of the caller ends.
//!
//! [`Log`]: evan::Log

mod conditional_append_outcome;
mod require_read_committed_error;

use evan::{AppendEventError, AppendOutcome, Event, Query};
use sqlx::PgConnection;

pub use self::conditional_append_outcome::ConditionalAppendOutcome;
use self::require_read_committed_error::RequireReadCommittedError;
use crate::database;
use crate::guard;
use crate::store;

/// The statement that PostgreSQL accepts only in a transaction
///
/// Outside a transaction, PostgreSQL rejects `LOCK TABLE`. Thus the function
/// stops before it takes the lock of the log, and the caller gets the error
/// of PostgreSQL. Without a transaction, the lock of the log ends with its
/// own statement. The insert after it is then not in the order of the log.
///
/// In a transaction, the statement takes the weakest lock on the table of
/// events. Each read of the table takes the same lock, so the statement
/// stops no other reader or writer.
const REQUIRE_TRANSACTION: &str = "LOCK TABLE evan_events IN ACCESS SHARE MODE";

/// The statement that reads the isolation level of the current transaction
const SELECT_ISOLATION_LEVEL: &str = "SELECT current_setting('transaction_isolation')";

/// The isolation level that an append that checks the log needs, as
/// PostgreSQL shows it
const READ_COMMITTED: &str = "read committed";

/// Records an event in a transaction of the caller
///
/// The function takes the lock of the log and inserts the event on the given
/// connection. It does not commit. The log keeps the event when the caller
/// commits the transaction, and the event is lost when the caller rolls the
/// transaction back. Thus the event and the other changes of the transaction
/// are saved together, or not at all.
///
/// A reader on a different connection returns the event only after the
/// commit.
///
/// If the log already holds an event with the same id, the function records
/// nothing and returns `Ok`. At the isolation level `REPEATABLE READ` or
/// `SERIALIZABLE`, PostgreSQL can reject such an event instead. The section
/// on errors tells when.
///
/// # The Lock of the Log
///
/// PostgreSQL holds the lock of the log until the transaction ends. Each
/// other append to the log waits for that moment, in each process. Thus
/// append as the last step of the transaction, and commit immediately after
/// it.
///
/// After the append, do not run a statement that waits for a different lock
/// in the transaction. Examples are an `UPDATE` of a row and an advance of a
/// [`TransactionalSubscription`]. A second transaction can hold that lock
/// and wait for the lock of the log. Then the two transactions wait for each
/// other, and PostgreSQL ends one of them with the SQLSTATE code `40P01`.
///
/// Also do not call [`Log::append`] or [`Selection::append`] on a log of the
/// same database before the commit. That append runs on a different
/// connection, and it waits for the lock that this transaction holds. The
/// transaction waits for that append, so neither one continues. PostgreSQL
/// cannot find this wait, because one half of it is in the application.
/// Record a second event with this function on the same connection, or
/// commit before the append.
///
/// # Errors
///
/// Returns [`AppendEventError::StoreUnavailable`] if the database cannot be
/// reached. Returns [`AppendEventError::StoreFailed`] for each other fault.
/// The source is the error of `sqlx`.
///
/// At the isolation level `REPEATABLE READ` or `SERIALIZABLE`, PostgreSQL
/// can reject an event that is already in the log with the SQLSTATE code
/// `40001`. This occurs if a different transaction committed the event after
/// the transaction of the caller started to read. Then roll the transaction
/// back and repeat the full transaction.
///
/// The connection must have an open transaction. The function first runs
/// `LOCK TABLE evan_events IN ACCESS SHARE MODE`, which PostgreSQL accepts
/// only in a transaction. Without one, PostgreSQL rejects this statement
/// with the SQLSTATE code `25P01`. The function then records nothing.
///
/// If PostgreSQL rejected a statement in a transaction, it rejects each
/// later statement of that transaction. Roll the transaction back before you
/// use the connection again.
///
/// [`Log::append`]: evan::Log::append
/// [`Selection::append`]: evan::Selection::append
/// [`TransactionalSubscription`]: crate::TransactionalSubscription
///
/// # Examples
///
/// ```
/// use evan::Event;
/// use evan_postgres::append_in_transaction;
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let mut transaction = pool.begin().await?;
/// sqlx::query("INSERT INTO accounts (owner) VALUES ('Ada')")
///     .execute(&mut *transaction)
///     .await?;
///
/// let event = Event::builder()
///     .kind("account.opened")
///     .payload(br#"{"owner":"Ada"}"#)
///     .build();
/// append_in_transaction(&mut transaction, event).await?;
/// transaction.commit().await?;
/// # Ok(())
/// # }
/// ```
pub async fn append_in_transaction(
    connection: &mut PgConnection,
    event: Event,
) -> Result<(), AppendEventError> {
    record(connection, &event)
        .await
        .map_err(database::append_error)
}

/// Records an event in a transaction of the caller, unless the log holds an
/// event that a query selects
///
/// The function is [`append_in_transaction`] with a condition, and it also
/// leaves the commit to the caller. It takes the lock of the log, and then
/// it looks for an event that the query selects. If the log holds one, the
/// function records nothing and returns
/// [`ConditionalAppendOutcome::Refused`]. If not, it records the event. An
/// event whose id the log already holds is an exception, which a later
/// paragraph describes.
///
/// The lock stays from the check until the transaction ends. Thus no other
/// append can record a selected event between the check and the commit. If
/// two transactions make the same call at the same time, the log records one
/// event and refuses the other.
///
/// Use the function for a fact that the log must hold only one time, such as
/// the claim of a username. Give a query that selects the event of the call.
/// If the query does not select it, a later call finds no event and records
/// a second one. The documentation of [`Query`] gives the rule of the
/// selection. A query without items selects no event, and an item without
/// kinds selects no event. The function then always records the event.
///
/// The check applies to each event of the log, also to an event that the
/// same transaction recorded before the call. Thus the log refuses the fact
/// for as long as it holds such an event.
///
/// The function cannot guard a decision that depends on what the selected
/// events contain. For such a decision, read the events with
/// [`select_in_transaction`] in your transaction, or with [`Log::select`].
///
/// If the log already holds an event with the same id, the function returns
/// [`ConditionalAppendOutcome::Recorded`], also when the query selects that
/// event. Thus the application can make the same call again after an error,
/// with a clone of the same event.
///
/// Build the event one time, before the first attempt. The connection can
/// fail after PostgreSQL committed the event, and before the application gets
/// the result. A second attempt with a new event has a new id. The function
/// then finds the first event and returns
/// [`ConditionalAppendOutcome::Refused`], although the event of the
/// application is in the log.
///
/// The id makes only the append of the event safe to repeat. A second attempt
/// also runs the other statements of the transaction again. Make these
/// statements safe to repeat as well.
///
/// The rules for the lock of the log in [`append_in_transaction`] also apply
/// to this function.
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
/// The source is then the error of `sqlx`.
///
/// Returns [`AppendEventError::StoreFailed`] also if the transaction has a
/// different isolation level than `READ COMMITTED`. The source then states
/// the level, and it is not an error of `sqlx`. The transaction stays
/// usable.
///
/// The connection must have an open transaction. The function first runs
/// `LOCK TABLE evan_events IN ACCESS SHARE MODE`, which PostgreSQL accepts
/// only in a transaction. Without one, PostgreSQL rejects this statement
/// with the SQLSTATE code `25P01`. The function then records nothing.
///
/// If PostgreSQL rejected a statement in a transaction, it rejects each
/// later statement of that transaction. Roll the transaction back before you
/// use the connection again.
///
/// [`Log::select`]: evan::Log::select
/// [`select_in_transaction`]: crate::select_in_transaction()
///
/// # Examples
///
/// ```
/// use evan::{Event, Kind, Query, QueryItem, Tag};
/// use evan_postgres::{ConditionalAppendOutcome, append_in_transaction_unless_selected};
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let claim = Query::any_of([QueryItem::builder()
///     .kinds([Kind::new("username.claimed")])
///     .tags([Tag::new("username:ada")])
///     .build()]);
/// let event = Event::builder()
///     .kind("username.claimed")
///     .tags([Tag::new("username:ada")])
///     .payload(br#"{"user":123}"#)
///     .build();
///
/// let mut transaction = pool.begin().await?;
/// match append_in_transaction_unless_selected(&mut transaction, event, &claim).await? {
///     ConditionalAppendOutcome::Recorded => transaction.commit().await?,
///     ConditionalAppendOutcome::Refused => transaction.rollback().await?,
/// }
/// # Ok(())
/// # }
/// ```
pub async fn append_in_transaction_unless_selected(
    connection: &mut PgConnection,
    event: Event,
    query: &Query,
) -> Result<ConditionalAppendOutcome, AppendEventError> {
    require_transaction(connection)
        .await
        .map_err(database::append_error)?;
    require_read_committed(connection).await?;

    let outcome =
        guard::record_unless_selected(connection, &event, query, guard::BEFORE_FIRST_EVENT)
            .await
            .map_err(database::append_error)?;

    match outcome {
        AppendOutcome::Recorded => Ok(ConditionalAppendOutcome::Recorded),
        AppendOutcome::SelectionOutdated => Ok(ConditionalAppendOutcome::Refused),
    }
}

/// Inserts an event under the lock of the log, in the open transaction of a
/// connection
///
/// # Errors
///
/// Returns the error of the driver if a statement fails. PostgreSQL rejects
/// the first statement if the connection has no open transaction, so the
/// function then changes nothing.
async fn record(connection: &mut PgConnection, event: &Event) -> Result<(), sqlx::Error> {
    require_transaction(connection).await?;

    store::record_under_lock(connection, event).await
}

/// Makes sure that the connection has an open transaction
///
/// # Errors
///
/// Returns the error of the driver if the statement fails. PostgreSQL
/// rejects the statement if the connection has no open transaction.
pub(crate) async fn require_transaction(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query(REQUIRE_TRANSACTION).execute(connection).await?;

    Ok(())
}

/// Makes sure that the transaction of the connection has the isolation level
/// `READ COMMITTED`
///
/// # Errors
///
/// Returns the error of an append with the error of the driver as its source
/// if the statement fails. Returns [`AppendEventError::StoreFailed`] with a
/// [`RequireReadCommittedError`] as its source for a different level.
pub(crate) async fn require_read_committed(
    connection: &mut PgConnection,
) -> Result<(), AppendEventError> {
    let level = sqlx::query_scalar::<_, String>(SELECT_ISOLATION_LEVEL)
        .fetch_one(connection)
        .await
        .map_err(database::append_error)?;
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

    use evan::{AppendEventError, Event, Kind, Log, Query, QueryItem, Tag};
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use sqlx::{PgPool, Postgres, Transaction};

    use super::{
        ConditionalAppendOutcome, append_in_transaction, append_in_transaction_unless_selected,
    };
    use crate::database;
    use crate::join::{TestFuture, join, join_all};
    use crate::{Store, migrate};

    /// The number of connections that make the same conditional append at
    /// the same time
    const APPENDERS: usize = 8;

    const BEGIN_REPEATABLE_READ: &str = "BEGIN ISOLATION LEVEL REPEATABLE READ";

    const BEGIN_SERIALIZABLE: &str = "BEGIN ISOLATION LEVEL SERIALIZABLE";

    fn tagged(kind: &str, tags: &[&str]) -> Event {
        Event::builder()
            .kind(kind)
            .tags(tags.iter().map(|tag| Tag::new(*tag)))
            .payload(Vec::new())
            .build()
    }

    fn claimed() -> Event {
        tagged("username.claimed", &["username:ada"])
    }

    fn query() -> Query {
        Query::any_of([QueryItem::builder()
            .kinds([Kind::new("username.claimed")])
            .tags([Tag::new("username:ada")])
            .build()])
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

    fn source_message(error: &AppendEventError) -> String {
        match error {
            AppendEventError::StoreFailed { source }
            | AppendEventError::StoreUnavailable { source } => source.to_string(),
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

    async fn begin(pool: &PgPool) -> Transaction<'static, Postgres> {
        pool.begin().await.expect("the transaction should begin")
    }

    async fn begin_with(pool: &PgPool, statement: &'static str) -> Transaction<'static, Postgres> {
        pool.begin_with(statement)
            .await
            .expect("the transaction should begin")
    }

    async fn commit(transaction: Transaction<'static, Postgres>) {
        transaction
            .commit()
            .await
            .expect("the commit should succeed");
    }

    async fn commit_after_pause(pool: &PgPool, transaction: Transaction<'static, Postgres>) {
        sqlx::query("SELECT pg_sleep(0.5)")
            .execute(pool)
            .await
            .expect("the pause should succeed");
        commit(transaction).await;
    }

    async fn append(transaction: &mut Transaction<'static, Postgres>, event: Event) {
        append_in_transaction(transaction, event)
            .await
            .expect("append_in_transaction should succeed");
    }

    async fn append_unless_selected(
        transaction: &mut Transaction<'static, Postgres>,
        event: Event,
    ) -> ConditionalAppendOutcome {
        append_in_transaction_unless_selected(transaction, event, &query())
            .await
            .expect("append_in_transaction_unless_selected should succeed")
    }

    async fn claim_and_commit(pool: &PgPool) -> ConditionalAppendOutcome {
        let transaction = begin(pool).await;

        claim_and_commit_in(transaction).await
    }

    async fn claim_and_commit_in(
        mut transaction: Transaction<'static, Postgres>,
    ) -> ConditionalAppendOutcome {
        let outcome = append_unless_selected(&mut transaction, claimed()).await;
        commit(transaction).await;

        outcome
    }

    async fn recorded(log: &Log) -> Vec<Event> {
        let mut subscription = log.subscribe("reader");
        let mut events = Vec::new();

        while let Some(recorded) = subscription.next().await.expect("next should succeed") {
            events.push(recorded.into_event());
        }

        events
    }

    async fn append_and_read(log: &Log, event: Event) -> Vec<Event> {
        log.append(event).await.expect("append should succeed");

        recorded(log).await
    }

    async fn create_accounts(pool: &PgPool) {
        sqlx::query("CREATE TABLE accounts (owner TEXT NOT NULL)")
            .execute(pool)
            .await
            .expect("the table should be created");
    }

    async fn insert_account(transaction: &mut Transaction<'static, Postgres>) {
        sqlx::query("INSERT INTO accounts (owner) VALUES ('Ada')")
            .execute(&mut **transaction)
            .await
            .expect("the insert should succeed");
    }

    async fn count_accounts(pool: &PgPool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM accounts")
            .fetch_one(pool)
            .await
            .expect("the count should succeed")
    }

    /// Returns the number of advisory locks that the database of the test
    /// holds
    ///
    /// The view shows the locks of each database of the server, and each
    /// test has a database of its own.
    async fn count_advisory_locks(pool: &PgPool) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM pg_locks
             WHERE locktype = 'advisory'
             AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
        )
        .fetch_one(pool)
        .await
        .expect("the count should succeed")
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_before_the_commit_shows_no_event_to_a_reader(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;

        append(&mut transaction, claimed()).await;
        let events = recorded(&log).await;

        assert!(events.is_empty());
    }

    #[sqlx::test(migrations = false)]
    #[expect(
        deprecated,
        reason = "The test reads the time, and the type of the time is not stable yet."
    )]
    async fn append_in_transaction_gives_the_event_the_time_of_the_insert(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let event = claimed();
        let id = event.id();
        let mut transaction = begin(&pool).await;
        let after_the_start = database::clock(&mut *transaction)
            .await
            .expect("the database should return its time");

        append(&mut transaction, event).await;
        commit(transaction).await;
        let recorded_at = log
            .find(id)
            .await
            .expect("find should succeed")
            .and_then(|event| event.recorded_at());

        assert!(recorded_at.is_some_and(|time| time >= after_the_start));
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_makes_a_later_append_wait_for_the_commit(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        let log = migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        append(&mut transaction, tagged("account.opened", &[])).await;

        let (events, ()) = join(
            append_and_read(&log, tagged("account.closed", &[])),
            commit_after_pause(&pool, transaction),
        )
        .await;

        assert_eq!(kinds(&events), ["account.opened", "account.closed"]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_of_a_recorded_event_records_nothing(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let event = claimed();
        log.append(event.clone())
            .await
            .expect("append should succeed");
        let mut transaction = begin(&pool).await;

        append(&mut transaction, event).await;
        commit(transaction).await;
        let events = recorded(&log).await;

        assert_eq!(events.len(), 1);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_outside_transaction_records_nothing(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");

        append_in_transaction(&mut connection, claimed())
            .await
            .expect_err("append_in_transaction should fail");
        let events = recorded(&log).await;

        assert!(events.is_empty());
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_outside_transaction_returns_the_sqlstate_of_the_rejection(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let error = append_in_transaction(&mut connection, claimed())
            .await
            .expect_err("append_in_transaction should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("25P01"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_records_an_equal_event(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let event = claimed();
        let mut transaction = begin(&pool).await;

        append(&mut transaction, event.clone()).await;
        commit(transaction).await;
        let events = recorded(&log).await;

        assert_eq!(events, [event]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_after_a_selected_event_of_the_same_transaction_returns_refused(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;
        append(&mut transaction, claimed()).await;

        let outcome = append_unless_selected(&mut transaction, claimed()).await;

        assert_eq!(outcome, ConditionalAppendOutcome::Refused);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_after_a_selected_event_records_nothing(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let _ = claim_and_commit(&pool).await;

        let _ = claim_and_commit(&pool).await;
        let events = recorded(&log).await;

        assert_eq!(events.len(), 1);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_after_a_selected_event_returns_refused(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let _ = claim_and_commit(&pool).await;

        let outcome = claim_and_commit(&pool).await;

        assert_eq!(outcome, ConditionalAppendOutcome::Refused);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_after_an_event_of_a_different_kind_returns_recorded(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        log.append(tagged("username.released", &["username:ada"]))
            .await
            .expect("append should succeed");

        let outcome = claim_and_commit(&pool).await;

        assert_eq!(outcome, ConditionalAppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_after_an_event_with_a_different_tag_returns_recorded(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        log.append(tagged("username.claimed", &["username:grace"]))
            .await
            .expect("append should succeed");

        let outcome = claim_and_commit(&pool).await;

        assert_eq!(outcome, ConditionalAppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_from_several_connections_at_the_same_time_records_one_event(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        migrated_log(&pool).await;
        let mut transactions = Vec::new();
        for _ in 0..APPENDERS {
            transactions.push(begin(&pool).await);
        }

        let claims: Vec<TestFuture<'_, ConditionalAppendOutcome>> = transactions
            .into_iter()
            .map(|transaction| -> TestFuture<'_, ConditionalAppendOutcome> {
                Box::pin(claim_and_commit_in(transaction))
            })
            .collect();
        let outcomes = join_all(claims).await;
        let recorded = outcomes
            .iter()
            .filter(|outcome| **outcome == ConditionalAppendOutcome::Recorded)
            .count();

        assert_eq!(recorded, 1);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_of_a_recorded_event_returns_recorded(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let event = claimed();
        log.append(event.clone())
            .await
            .expect("append should succeed");
        let mut transaction = begin(&pool).await;

        let outcome = append_unless_selected(&mut transaction, event).await;

        assert_eq!(outcome, ConditionalAppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_on_an_empty_log_records_an_equal_event(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let event = claimed();
        let mut transaction = begin(&pool).await;

        let _ = append_unless_selected(&mut transaction, event.clone()).await;
        commit(transaction).await;
        let events = recorded(&log).await;

        assert_eq!(events, [event]);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_on_an_empty_log_returns_recorded(pool: PgPool) {
        migrated_log(&pool).await;

        let outcome = claim_and_commit(&pool).await;

        assert_eq!(outcome, ConditionalAppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_outside_transaction_returns_the_sqlstate_of_the_rejection(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let mut connection = pool.acquire().await.expect("the pool should connect");

        let error = append_in_transaction_unless_selected(&mut connection, claimed(), &query())
            .await
            .expect_err("append_in_transaction_unless_selected should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("25P01"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_while_an_append_of_a_selected_event_is_open_returns_refused(
        pool_options: PgPoolOptions,
        connect_options: PgConnectOptions,
    ) {
        let pool = pool_with_connections(pool_options, connect_options).await;
        migrated_log(&pool).await;
        let mut earlier = begin(&pool).await;
        append(&mut earlier, claimed()).await;

        let (outcome, ()) = join(claim_and_commit(&pool), commit_after_pause(&pool, earlier)).await;

        assert_eq!(outcome, ConditionalAppendOutcome::Refused);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_with_a_query_without_kinds_returns_recorded(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let _ = claim_and_commit(&pool).await;
        let query = Query::any_of([QueryItem::builder().kinds([]).build()]);
        let mut transaction = begin(&pool).await;

        let outcome = append_in_transaction_unless_selected(&mut transaction, claimed(), &query)
            .await
            .expect("append_in_transaction_unless_selected should succeed");

        assert_eq!(outcome, ConditionalAppendOutcome::Recorded);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_with_repeatable_read_returns_store_failed(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let mut transaction = begin_with(&pool, BEGIN_REPEATABLE_READ).await;

        let error = append_in_transaction_unless_selected(&mut transaction, claimed(), &query())
            .await
            .expect_err("append_in_transaction_unless_selected should fail");

        assert_eq!(variant(&error), "store failed");
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_with_repeatable_read_takes_no_lock_of_the_log(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let mut transaction = begin_with(&pool, BEGIN_REPEATABLE_READ).await;

        append_in_transaction_unless_selected(&mut transaction, claimed(), &query())
            .await
            .expect_err("append_in_transaction_unless_selected should fail");
        let locks = count_advisory_locks(&pool).await;

        assert_eq!(locks, 0);
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_with_rollback_records_nothing(pool: PgPool) {
        let log = migrated_log(&pool).await;
        let mut transaction = begin(&pool).await;

        let _ = append_unless_selected(&mut transaction, claimed()).await;
        transaction
            .rollback()
            .await
            .expect("the rollback should succeed");
        let events = recorded(&log).await;

        assert!(events.is_empty());
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_unless_selected_with_serializable_states_the_level_in_the_source(
        pool: PgPool,
    ) {
        migrated_log(&pool).await;
        let mut transaction = begin_with(&pool, BEGIN_SERIALIZABLE).await;

        let error = append_in_transaction_unless_selected(&mut transaction, claimed(), &query())
            .await
            .expect_err("append_in_transaction_unless_selected should fail");

        assert_eq!(
            source_message(&error),
            "the transaction has the isolation level `serializable`, but a conditional append \
             or an append through a selection needs `read committed`"
        );
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_with_commit_keeps_the_event_and_the_row_of_the_application(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        create_accounts(&pool).await;
        let mut transaction = begin(&pool).await;
        insert_account(&mut transaction).await;

        append(&mut transaction, tagged("account.opened", &[])).await;
        commit(transaction).await;
        let saved = (count_accounts(&pool).await, recorded(&log).await.len());

        assert_eq!(saved, (1, 1));
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_with_repeatable_read_of_an_event_committed_after_the_snapshot_returns_the_sqlstate_of_the_conflict(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        let event = claimed();
        let mut transaction = begin_with(&pool, BEGIN_REPEATABLE_READ).await;
        sqlx::query("SELECT COUNT(*) FROM evan_events")
            .execute(&mut *transaction)
            .await
            .expect("the read should succeed");
        log.append(event.clone())
            .await
            .expect("append should succeed");

        let error = append_in_transaction(&mut transaction, event)
            .await
            .expect_err("append_in_transaction should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("40001"));
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_with_rollback_keeps_no_event_and_no_row_of_the_application(
        pool: PgPool,
    ) {
        let log = migrated_log(&pool).await;
        create_accounts(&pool).await;
        let mut transaction = begin(&pool).await;
        insert_account(&mut transaction).await;

        append(&mut transaction, tagged("account.opened", &[])).await;
        transaction
            .rollback()
            .await
            .expect("the rollback should succeed");
        let saved = (count_accounts(&pool).await, recorded(&log).await.len());

        assert_eq!(saved, (0, 0));
    }

    #[sqlx::test(migrations = false)]
    async fn append_in_transaction_without_schema_returns_the_sqlstate_of_the_missing_table(
        pool: PgPool,
    ) {
        let mut transaction = begin(&pool).await;

        let error = append_in_transaction(&mut transaction, claimed())
            .await
            .expect_err("append_in_transaction should fail");

        assert_eq!(sqlstate(&error).as_deref(), Some("42P01"));
    }
}
