//! The error of a migration of the schema

use std::error::Error;

use sqlx::migrate::MigrateError;

use crate::database;

/// An error that [`migrate`] returns when it cannot migrate the schema of the
/// log
///
/// The source of each variant is the error of the migrations of `sqlx`, a
/// `sqlx::migrate::MigrateError`. If PostgreSQL rejected a statement, the
/// source of that error has the diagnostic of the database.
///
/// Each migration runs in a transaction of its own. Thus after an error, the
/// database contains each migration either fully or not at all. A later call
/// to [`migrate`] continues with the first migration that is not applied.
///
/// [`migrate`] releases the lock of the migrations before it returns an
/// error. Thus a second call is safe after each error.
///
/// [`migrate`]: crate::migrate()
///
/// # Examples
///
/// This function makes a second attempt when the database cannot be reached.
///
/// ```
/// use evan_postgres::{MigrateSchemaError, migrate};
///
/// async fn prepare(pool: &sqlx::PgPool) -> Result<(), MigrateSchemaError> {
///     let Err(error) = migrate(pool).await else {
///         return Ok(());
///     };
///
///     match error {
///         MigrateSchemaError::StoreUnavailable { .. } => migrate(pool).await,
///         MigrateSchemaError::SchemaMismatched { .. }
///         | MigrateSchemaError::StatementRejected { .. }
///         | MigrateSchemaError::StoreFailed { .. } => Err(error),
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
pub enum MigrateSchemaError {
    /// The database cannot be reached, or the pool gave no connection
    #[error("failed to reach the database")]
    StoreUnavailable {
        /// The error of the migrations of `sqlx`
        source: Box<dyn Error + Send + Sync>,
    },

    /// The record of applied migrations does not agree with this version of
    /// the crate
    ///
    /// For example, a newer version of the crate applied a migration that
    /// this version does not contain.
    #[error("failed to migrate the schema, because its record does not agree with the crate")]
    SchemaMismatched {
        /// The error of the migrations of the database driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database refused a statement of the migration and returned an
    /// error
    ///
    /// For example, the user of the connection has no permission to create a
    /// table.
    #[error("failed to migrate the schema, because the database rejected a statement")]
    StatementRejected {
        /// The error of the migrations of `sqlx`
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database driver reported a different fault
    #[error("failed to migrate the schema")]
    StoreFailed {
        /// The error of the migrations of `sqlx`
        source: Box<dyn Error + Send + Sync>,
    },
}

impl MigrateSchemaError {
    /// Returns the variant that agrees with an error of the migrations
    ///
    /// A statement that failed goes to the variant of its cause. A record
    /// that does not agree with the embedded migrations becomes
    /// [`MigrateSchemaError::SchemaMismatched`]. The variant keeps the full
    /// error of the migrations as its source, so the version of a failed
    /// migration stays in the chain.
    pub(super) fn from_migrate_error(error: MigrateError) -> Self {
        match &error {
            MigrateError::Execute(cause) | MigrateError::ExecuteMigration(cause, _) => {
                if database::is_unavailable(cause) {
                    return Self::StoreUnavailable {
                        source: Box::new(error),
                    };
                }

                if cause.as_database_error().is_some() {
                    return Self::StatementRejected {
                        source: Box::new(error),
                    };
                }

                Self::StoreFailed {
                    source: Box::new(error),
                }
            }
            MigrateError::VersionMissing(_)
            | MigrateError::VersionMismatch(_)
            | MigrateError::VersionNotPresent(_)
            | MigrateError::VersionTooOld(..)
            | MigrateError::VersionTooNew(..)
            | MigrateError::Dirty(_) => Self::SchemaMismatched {
                source: Box::new(error),
            },
            MigrateError::Source(_)
            | MigrateError::ForceNotSupported
            | MigrateError::CreateSchemasNotSupported(_)
            | MigrateError::SkipNotSupported() => Self::StoreFailed {
                source: Box::new(error),
            },
            _ => Self::StoreFailed {
                source: Box::new(error),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::error::Error;
    use std::io;

    use sqlx::migrate::MigrateError;

    use super::MigrateSchemaError;

    fn cause() -> Box<dyn Error + Send + Sync> {
        Box::new(io::Error::other("connection refused"))
    }

    fn failed_version(error: &MigrateSchemaError) -> Option<i64> {
        let source = error.source()?.downcast_ref::<MigrateError>()?;

        match source {
            MigrateError::ExecuteMigration(_, version) => Some(*version),
            _ => None,
        }
    }

    fn variant(error: &MigrateSchemaError) -> &'static str {
        match error {
            MigrateSchemaError::StoreUnavailable { .. } => "store unavailable",
            MigrateSchemaError::SchemaMismatched { .. } => "schema mismatched",
            MigrateSchemaError::StatementRejected { .. } => "statement rejected",
            MigrateSchemaError::StoreFailed { .. } => "store failed",
        }
    }

    #[test]
    fn from_migrate_error_keeps_the_version_of_the_failed_migration() {
        let error = MigrateError::ExecuteMigration(sqlx::Error::PoolClosed, 7);

        let error = MigrateSchemaError::from_migrate_error(error);

        assert_eq!(failed_version(&error), Some(7));
    }

    #[test]
    fn from_migrate_error_with_failed_statement_returns_the_variant_of_its_fault() {
        let error = MigrateError::ExecuteMigration(sqlx::Error::PoolClosed, 1);

        let error = MigrateSchemaError::from_migrate_error(error);

        assert_eq!(variant(&error), "store unavailable");
    }

    #[test]
    fn from_migrate_error_with_modified_migration_returns_schema_mismatched() {
        let error = MigrateError::VersionMismatch(1);

        let error = MigrateSchemaError::from_migrate_error(error);

        assert_eq!(variant(&error), "schema mismatched");
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<MigrateSchemaError>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<MigrateSchemaError>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<MigrateSchemaError>();
    }

    #[test]
    fn source_returns_the_cause() {
        let error = MigrateSchemaError::StoreUnavailable { source: cause() };

        let source = error.source().map(ToString::to_string);

        assert_eq!(source, Some("connection refused".to_owned()));
    }

    #[test]
    fn to_string_with_schema_mismatched_states_the_record() {
        let error = MigrateSchemaError::SchemaMismatched { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to migrate the schema, because its record does not agree with the crate"
        );
    }

    #[test]
    fn to_string_with_statement_rejected_states_the_rejection() {
        let error = MigrateSchemaError::StatementRejected { source: cause() };

        let message = error.to_string();

        assert_eq!(
            message,
            "failed to migrate the schema, because the database rejected a statement"
        );
    }

    #[test]
    fn to_string_with_store_failed_states_the_failed_migration() {
        let error = MigrateSchemaError::StoreFailed { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to migrate the schema");
    }

    #[test]
    fn to_string_with_store_unavailable_states_the_unreachable_database() {
        let error = MigrateSchemaError::StoreUnavailable { source: cause() };

        let message = error.to_string();

        assert_eq!(message, "failed to reach the database");
    }
}
