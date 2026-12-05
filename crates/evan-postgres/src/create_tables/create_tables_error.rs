//! The error of the creation of the tables

use std::error::Error;

use crate::database;

/// An error that [`create_tables`] returns when it cannot create the tables
/// of the log
///
/// Each variant keeps the error of the database driver as its `source`. Thus
/// a reporter that shows the chain of sources shows the details of the
/// database.
///
/// PostgreSQL runs the statements of [`create_tables`] as one unit. Thus
/// after a rejected statement, the database contains none of the tables of
/// that call. If the connection has an open transaction, PostgreSQL also
/// stops that transaction. Then roll the transaction back before you use the
/// connection again.
///
/// [`create_tables`]: crate::create_tables()
///
/// # Examples
///
/// ```
/// use evan_postgres::{CreateTablesError, create_tables};
///
/// # async fn example(pool: sqlx::PgPool) -> Result<(), Box<dyn std::error::Error>> {
/// let mut transaction = pool.begin().await?;
///
/// let result: Result<(), CreateTablesError> = create_tables(&mut transaction).await;
/// if let Err(error) = result {
///     transaction.rollback().await?;
///     return Err(error.into());
/// }
///
/// transaction.commit().await?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum CreateTablesError {
    /// The database cannot be reached
    #[error("failed to reach the database")]
    StoreUnavailable {
        /// The error of the database driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database refused a statement and returned an error
    ///
    /// For example, the database already contains a table of the log, or the
    /// user of the connection has no permission to create a table.
    #[error("failed to create the tables, because the database rejected a statement")]
    StatementRejected {
        /// The error of the database driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database driver reported a different fault
    #[error("failed to create the tables")]
    StoreFailed {
        /// The error of the database driver
        source: Box<dyn Error + Send + Sync>,
    },
}

impl CreateTablesError {
    /// Returns the variant that agrees with an error of the database driver
    ///
    /// An error that tells that the database cannot be reached becomes
    /// [`CreateTablesError::StoreUnavailable`]. Each other error that the
    /// database returned becomes [`CreateTablesError::StatementRejected`].
    pub(super) fn from_driver_error(error: sqlx::Error) -> Self {
        if database::is_unavailable(&error) {
            return Self::StoreUnavailable {
                source: Box::new(error),
            };
        }

        if error.as_database_error().is_some() {
            return Self::StatementRejected {
                source: Box::new(error),
            };
        }

        Self::StoreFailed {
            source: Box::new(error),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::error::Error;
    use std::io;

    use super::CreateTablesError;

    fn cause() -> Box<dyn Error + Send + Sync> {
        Box::new(io::Error::other("connection refused"))
    }

    fn variant(error: &CreateTablesError) -> &'static str {
        match error {
            CreateTablesError::StoreUnavailable { .. } => "store unavailable",
            CreateTablesError::StatementRejected { .. } => "statement rejected",
            CreateTablesError::StoreFailed { .. } => "store failed",
        }
    }

    #[test]
    fn from_driver_error_with_closed_pool_returns_store_unavailable() {
        let error = sqlx::Error::PoolClosed;

        let error = CreateTablesError::from_driver_error(error);

        assert_eq!(variant(&error), "store unavailable");
    }

    #[test]
    fn from_driver_error_with_protocol_error_returns_store_failed() {
        let error = sqlx::Error::Protocol("unexpected message".to_owned());

        let error = CreateTablesError::from_driver_error(error);

        assert_eq!(variant(&error), "store failed");
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<CreateTablesError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<CreateTablesError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<CreateTablesError>();
    }

    #[test]
    fn source_returns_the_cause() {
        let error = CreateTablesError::StoreUnavailable { source: cause() };

        let source = error.source().map(ToString::to_string);

        assert_eq!(source, Some("connection refused".to_owned()));
    }

    #[test]
    fn to_string_with_statement_rejected_states_the_rejection() {
        let error = CreateTablesError::StatementRejected { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to create the tables, because the database rejected a statement"
        );
    }

    #[test]
    fn to_string_with_store_failed_states_the_failed_creation() {
        let error = CreateTablesError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to create the tables");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unreachable_database() {
        let error = CreateTablesError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to reach the database");
    }
}
