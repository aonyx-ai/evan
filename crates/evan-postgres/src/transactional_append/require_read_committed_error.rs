//! The error of a transaction that has the wrong isolation level

/// The reason why a transaction cannot run an append that checks the log
///
/// A conditional append and an append through a selection in a transaction
/// return this error as the source of their `StoreFailed` error. The driver
/// reported no fault, so the source of that error is not an error of `sqlx`.
#[derive(Debug, thiserror::Error)]
pub(super) enum RequireReadCommittedError {
    /// The transaction has a different isolation level than `READ COMMITTED`
    ///
    /// The function found the level before it took the lock of the log. Thus
    /// the transaction is not changed, and the caller can still use it.
    #[error(
        "the transaction has the isolation level `{level}`, but a conditional append or an append through a selection needs `read committed`"
    )]
    UnsupportedLevel {
        /// The isolation level of the transaction, as PostgreSQL shows it
        level: String,
    },
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::RequireReadCommittedError;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<RequireReadCommittedError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<RequireReadCommittedError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<RequireReadCommittedError>();
    }

    #[test]
    fn to_string_with_unsupported_level_gives_the_level() {
        let error = RequireReadCommittedError::UnsupportedLevel {
            level: "serializable".to_owned(),
        };

        let message = error.to_string();

        assert_eq!(
            message,
            "the transaction has the isolation level `serializable`, but a conditional append \
             or an append through a selection needs `read committed`"
        );
    }
}
