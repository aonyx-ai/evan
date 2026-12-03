//! The classes of the faults that the database and its driver report
//!
//! Each public error of the crate has the same few classes of cause. This
//! module sorts an error of the driver into one of these classes in one place.
//! Each public error then converts the class into its own variant. Thus no
//! public signature shows a type of the driver.

use std::borrow::Cow;
use std::error::Error;

/// The SQLSTATE code that PostgreSQL returns for a table that does not exist
const UNDEFINED_TABLE: &str = "42P01";

/// The SQLSTATE codes, or their prefixes, that tell that the database stops
/// or refuses connections
///
/// The class `08` contains the connection exceptions. The codes `57P01` to
/// `57P03` tell that the server shuts down or cannot accept a connection now.
const UNAVAILABLE_CODES: [&str; 4] = ["08", "57P01", "57P02", "57P03"];

/// A failed call to the database, sorted into the class of its cause
///
/// Each variant keeps the error of the driver as its source, so a reporter can
/// still show the full chain.
#[derive(Debug)]
pub(crate) enum StoreFault {
    /// The database cannot be reached, or the pool has no open connection
    Unavailable {
        /// The error of the driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The table of events does not exist, because the schema was not created
    SchemaMissing {
        /// The error of the driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The database refused a statement and returned an error for it
    Rejected {
        /// The error of the driver
        source: Box<dyn Error + Send + Sync>,
    },

    /// The driver reported a fault that the other classes do not contain
    DriverFailed {
        /// The error of the driver
        source: Box<dyn Error + Send + Sync>,
    },
}

impl StoreFault {
    /// Returns the class of an error of the driver
    ///
    /// The function looks at the variant of the error. For an error that the
    /// database returned, it also looks at the SQLSTATE code. A fault that
    /// it does not recognize goes into [`StoreFault::DriverFailed`].
    pub(crate) fn classify(error: sqlx::Error) -> Self {
        match &error {
            sqlx::Error::Io(_)
            | sqlx::Error::Tls(_)
            | sqlx::Error::PoolTimedOut
            | sqlx::Error::PoolClosed
            | sqlx::Error::WorkerCrashed => Self::Unavailable {
                source: Box::new(error),
            },
            sqlx::Error::Database(_) => Self::classify_database_error(error),
            sqlx::Error::Configuration(_)
            | sqlx::Error::InvalidArgument(_)
            | sqlx::Error::Protocol(_)
            | sqlx::Error::RowNotFound
            | sqlx::Error::TypeNotFound { .. }
            | sqlx::Error::ColumnIndexOutOfBounds { .. }
            | sqlx::Error::ColumnNotFound(_)
            | sqlx::Error::ColumnDecode { .. }
            | sqlx::Error::Encode(_)
            | sqlx::Error::Decode(_)
            | sqlx::Error::AnyDriverError(_)
            | sqlx::Error::InvalidSavePointStatement
            | sqlx::Error::BeginFailed => Self::DriverFailed {
                source: Box::new(error),
            },
            _ => Self::DriverFailed {
                source: Box::new(error),
            },
        }
    }

    /// Returns the class of an error that the database returned
    ///
    /// The function sorts the error by its SQLSTATE code, and it keeps the
    /// error as the source. An error without a code is a rejected statement.
    fn classify_database_error(error: sqlx::Error) -> Self {
        let code = error
            .as_database_error()
            .and_then(|database| database.code())
            .map(Cow::into_owned)
            .unwrap_or_default();

        if code == UNDEFINED_TABLE {
            return Self::SchemaMissing {
                source: Box::new(error),
            };
        }

        if UNAVAILABLE_CODES
            .iter()
            .any(|prefix| code.starts_with(prefix))
        {
            return Self::Unavailable {
                source: Box::new(error),
            };
        }

        Self::Rejected {
            source: Box::new(error),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::io;

    use super::StoreFault;

    fn class(fault: &StoreFault) -> &'static str {
        match fault {
            StoreFault::Unavailable { .. } => "unavailable",
            StoreFault::SchemaMissing { .. } => "schema missing",
            StoreFault::Rejected { .. } => "rejected",
            StoreFault::DriverFailed { .. } => "driver failed",
        }
    }

    #[test]
    fn classify_with_closed_pool_returns_unavailable() {
        let error = sqlx::Error::PoolClosed;

        let fault = StoreFault::classify(error);

        assert_eq!(class(&fault), "unavailable");
    }

    #[test]
    fn classify_with_io_error_returns_unavailable() {
        let error = sqlx::Error::Io(io::Error::from(io::ErrorKind::ConnectionRefused));

        let fault = StoreFault::classify(error);

        assert_eq!(class(&fault), "unavailable");
    }

    #[test]
    fn classify_with_pool_timeout_returns_unavailable() {
        let error = sqlx::Error::PoolTimedOut;

        let fault = StoreFault::classify(error);

        assert_eq!(class(&fault), "unavailable");
    }

    #[test]
    fn classify_with_protocol_error_returns_driver_failed() {
        let error = sqlx::Error::Protocol("unexpected message".to_owned());

        let fault = StoreFault::classify(error);

        assert_eq!(class(&fault), "driver failed");
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<StoreFault>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<StoreFault>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<StoreFault>();
    }
}
