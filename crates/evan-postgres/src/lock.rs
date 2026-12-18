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

/// PROTOTYPE: the guard of the condition of an append, from `EVAN_GUARD`
///
/// The variable selects one of the guards that the ticket aonyx-ai/evan#91
/// compares. Without the variable, the crate behaves as the reader
/// prototype.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub(crate) enum Mode {
    /// A conditional append takes the lock of the log, and an append
    /// without a condition takes no lock
    Log,

    /// Each insert takes the lock of the log in shared mode, and a
    /// conditional append takes it in exclusive mode
    Shared,

    /// Each insert takes a shared lock for its kind and each of its tags,
    /// and a conditional append takes the locks of its query in exclusive
    /// mode
    Tags,
}

impl Mode {
    /// Returns the guard that `EVAN_GUARD` selects
    pub(crate) fn current() -> Self {
        static MODE: std::sync::OnceLock<Mode> = std::sync::OnceLock::new();

        *MODE.get_or_init(|| match std::env::var("EVAN_GUARD").as_deref() {
            Ok("shared") => Self::Shared,
            Ok("tags") => Self::Tags,
            Ok("log") | Err(_) => Self::Log,
            Ok(other) => {
                eprintln!("unknown EVAN_GUARD {other}, using log");
                Self::Log
            }
        })
    }

    /// Returns the text of the guard in the table `evan_guard`
    const fn as_str(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Shared => "shared",
            Self::Tags => "tags",
        }
    }
}

/// Writes the guard of `EVAN_GUARD` to the database, for the triggers
pub(crate) async fn apply_mode(connection: &mut PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE evan_guard SET mode = $1 WHERE mode <> $1")
        .bind(Mode::current().as_str())
        .execute(connection)
        .await?;

    Ok(())
}

/// Takes the locks of a conditional append for the current transaction
///
/// The statement runs before the insert, so that the check of the insert
/// reads each event that was committed before the locks were granted.
pub(crate) async fn acquire_for_condition(
    connection: &mut PgConnection,
    query: &evan::Query,
    event: &evan::Event,
) -> Result<(), sqlx::Error> {
    match Mode::current() {
        Mode::Log | Mode::Shared => acquire(connection).await,
        Mode::Tags => {
            let mut tags: Vec<&str> = Vec::new();
            let mut kinds: Vec<&str> = Vec::new();
            for item in query.items() {
                if item.tags().is_empty() {
                    kinds.extend(item.kinds().iter().map(evan::Kind::get));
                } else {
                    tags.extend(item.tags().iter().map(evan::Tag::get));
                }
            }
            let event_tags: Vec<&str> = event.tags().iter().map(evan::Tag::get).collect();

            sqlx::query("SELECT evan_lock_condition($1, $2, $3, $4)")
                .bind(tags)
                .bind(kinds)
                .bind(event_tags)
                .bind(event.kind().get())
                .execute(connection)
                .await?;

            Ok(())
        }
    }
}
