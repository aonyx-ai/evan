//! The error of a creation of the tables

use std::error::Error;

use crate::database;

/// An error that [`create_tables`] returns when it cannot create the tables
///
/// The source of each variant is the error of Laravel.
///
/// [`create_tables`]: crate::create_tables()
///
/// # Examples
///
/// ```
/// use evan_laravel::CreateTablesError;
///
/// fn advice(error: &CreateTablesError) -> &'static str {
///     match error {
///         CreateTablesError::StoreUnavailable { .. } => "run the migration again later",
///         CreateTablesError::StoreFailed { .. } => "read the source of the error",
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum CreateTablesError {
    /// The database cannot be reached now
    ///
    /// A later call can succeed without a change to the application.
    #[error("failed to create the tables of the log, because the store is unavailable")]
    StoreUnavailable {
        /// The error of Laravel
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database reported a different fault
    ///
    /// If PostgreSQL rejected a statement, the source contains the
    /// diagnostic of the server, with its SQLSTATE code. A table that exists
    /// already gives the code `42P07`.
    #[error("failed to create the tables of the log")]
    StoreFailed {
        /// The error of Laravel
        source: Box<dyn Error + Send + Sync>,
    },
}

impl CreateTablesError {
    /// Returns the variant that agrees with an error of the database
    ///
    /// The variant keeps the error of Laravel as its source.
    pub(super) fn from_driver(error: laravel::Error) -> Self {
        if database::is_unavailable(&error) {
            return Self::StoreUnavailable {
                source: error.into(),
            };
        }

        Self::StoreFailed {
            source: error.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::CreateTablesError;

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
}
