//! The lock that puts the appends of the log in one order
//!
//! Each append takes the lock before it inserts an event, and the lock stays
//! until the transaction ends. Thus the appends commit in the order of their
//! positions, and a reader never skips an event that commits late. The key
//! is the same as the key of `evan-postgres`. Thus an application can use the
//! two crates on one database during a change from one to the other.

use laravel::Result;
use laravel::db::Transaction;

/// The key of the advisory lock of the log, the bytes of `evan` as a number
const LOCK_KEY: i64 = 0x6576_616E;

/// Takes the lock of the log in a transaction
///
/// The lock stays until the transaction ends, also in a savepoint. The call
/// waits while a different transaction holds the lock.
///
/// # Errors
///
/// Returns the error of the database if the statement fails.
pub(crate) async fn acquire(transaction: &mut Transaction<'_>) -> Result<()> {
    transaction
        .query("SELECT pg_advisory_xact_lock($1::BIGINT)")
        .bind(LOCK_KEY)
        .statement()
        .await?;

    Ok(())
}
