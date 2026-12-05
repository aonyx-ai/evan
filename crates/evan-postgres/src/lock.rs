//! The advisory lock that puts the writers of the log in one order
//!
//! PostgreSQL gives each new row of the table of events a position from a
//! sequence. Two transactions can commit in the opposite order of their
//! positions. Then a reader can see a higher position before a lower one, move
//! past the lower one, and never return it.
//!
//! To prevent this, each append takes one advisory lock in its transaction.
//! PostgreSQL holds the lock until the transaction ends. Thus an append gets
//! its position only after the previous append committed, and a position
//! never becomes visible before a lower one.

use sqlx::PgConnection;

/// The key of the advisory lock that each append to the log takes
///
/// The value is the ASCII text `evan`, read as a big-endian number. It is
/// part of the contract of the crate, because an application must not use the
/// same key for its own advisory locks.
const LOCK_KEY: i64 = 0x6576_616E;

/// The statement that opens a transaction that an append of the log owns
///
/// An append must see each event that was committed before its transaction
/// got the lock of the log. With `READ COMMITTED`, each statement sees the
/// data that is committed when the statement starts. A stricter level sees
/// the data from the start of the transaction, which is before the wait for
/// the lock. Thus the statement sets the level, and the default of the
/// database has no effect.
pub(crate) const BEGIN_READ_COMMITTED: &str = "BEGIN ISOLATION LEVEL READ COMMITTED";

/// Takes the advisory lock of the log for the current transaction
///
/// The function waits until no other transaction holds the lock. PostgreSQL
/// releases the lock when the transaction commits or rolls back, so the caller
/// must call this function inside a transaction. Outside a transaction, the
/// lock is released at the end of the statement and protects nothing.
///
/// # Errors
///
/// Returns the error of the driver if the statement fails.
pub(crate) async fn acquire(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(LOCK_KEY)
        .execute(connection)
        .await?;

    Ok(())
}
