//! The time of recording as PostgreSQL keeps it

use std::time::{Duration, SystemTime};

use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::postgres::types::Oid;
use sqlx::postgres::{PgArgumentBuffer, PgTypeInfo, PgValueRef, Postgres};
use sqlx::{Decode, Encode, Type};

/// The number of seconds from the Unix epoch to the epoch of PostgreSQL,
/// which is 2000-01-01 in UTC
const POSTGRES_EPOCH_SECONDS: u64 = 946_684_800;

/// The number that PostgreSQL sends and receives for the value `-infinity`
const MINUS_INFINITY: i64 = i64::MIN;

/// The number that PostgreSQL sends and receives for the value `infinity`
const INFINITY: i64 = i64::MAX;

/// The object identifier of the type `TIMESTAMPTZ`
///
/// PostgreSQL gives each built-in type the same identifier in each database.
const TIMESTAMPTZ: Oid = Oid(1184);

/// A time that the crate writes to a column of the type `TIMESTAMPTZ`, or
/// reads from it
///
/// PostgreSQL sends and receives such a time as the number of microseconds
/// after its epoch, which is 2000-01-01 in UTC. This type changes a
/// [`SystemTime`] to that number and back. So the crate needs no package for
/// dates and times, and the time loses nothing on its way to the database
/// and back.
///
/// The type holds the time and its number together, and each constructor
/// makes sure that both are valid. So a bind of a timestamp cannot fail. A
/// failed bind of a `QueryBuilder` of `sqlx` panics, and does not return an
/// error.
///
/// PostgreSQL keeps the values `infinity` and `-infinity` as the largest and
/// the smallest number. The type refuses these two numbers in both
/// directions. A time that the type writes thus never becomes an infinite
/// value, and a read of an infinite value fails.
///
/// PostgreSQL has a smaller range of times than the number. The database
/// rejects a time outside its range, and the statement then fails.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub(crate) struct Timestamp {
    /// The time, which PostgreSQL can keep and which the system can hold
    time: SystemTime,

    /// The number of microseconds from the epoch of PostgreSQL to the time,
    /// which is never the number of an infinite value
    microseconds: i64,
}

impl Timestamp {
    /// Returns the timestamp of a time
    ///
    /// The timestamp drops the part of the time that is smaller than a
    /// microsecond. The builder of an event keeps whole microseconds already.
    ///
    /// # Errors
    ///
    /// Returns [`sqlx::Error::Encode`] if the number of microseconds does not
    /// fit into an `i64`, or if it is the number of an infinite value. Such a
    /// time is more than 290,000 years away from 2000.
    pub(crate) fn new(time: SystemTime) -> Result<Self, sqlx::Error> {
        let Some(microseconds) = microseconds_after_postgres_epoch(time) else {
            return Err(sqlx::Error::Encode(
                format!("the time {time:?} is outside the range of PostgreSQL").into(),
            ));
        };

        Ok(Self { time, microseconds })
    }

    /// Returns the number of microseconds after the epoch of PostgreSQL
    pub(crate) const fn microseconds(self) -> i64 {
        self.microseconds
    }

    /// Returns the time of the timestamp
    pub(crate) const fn get(self) -> SystemTime {
        self.time
    }
}

impl<'r> Decode<'r, Postgres> for Timestamp {
    fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
        let microseconds = <i64 as Decode<Postgres>>::decode(value)?;

        let Some(time) = time_after_postgres_epoch(microseconds) else {
            return Err(format!(
                "the time {microseconds} microseconds after 2000-01-01 is infinite or outside the range of the system"
            )
            .into());
        };

        Ok(Self { time, microseconds })
    }
}

impl Encode<'_, Postgres> for Timestamp {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        <i64 as Encode<Postgres>>::encode_by_ref(&self.microseconds, buf)
    }

    fn size_hint(&self) -> usize {
        size_of::<i64>()
    }
}

impl Type<Postgres> for Timestamp {
    fn type_info() -> PgTypeInfo {
        PgTypeInfo::with_oid(TIMESTAMPTZ)
    }
}

/// Returns 2000-01-01 in UTC, the epoch of PostgreSQL
fn postgres_epoch() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(POSTGRES_EPOCH_SECONDS)
}

/// Returns a number of microseconds if it is not the number of an infinite
/// value
fn finite(microseconds: i64) -> Option<i64> {
    match microseconds {
        MINUS_INFINITY | INFINITY => None,
        finite => Some(finite),
    }
}

/// Returns the number of whole microseconds from the epoch of PostgreSQL to
/// a time
///
/// A negative number gives a time before that epoch. The function drops a
/// part smaller than a microsecond toward that epoch. It returns `None` when
/// the number does not fit into an `i64`, or when it is the number of an
/// infinite value.
fn microseconds_after_postgres_epoch(time: SystemTime) -> Option<i64> {
    let microseconds = match time.duration_since(postgres_epoch()) {
        Ok(after) => i64::try_from(after.as_micros()).ok()?,
        Err(before) => i64::try_from(before.duration().as_micros())
            .ok()?
            .checked_neg()?,
    };

    finite(microseconds)
}

/// Returns the time that is a number of microseconds after the epoch of
/// PostgreSQL
///
/// A negative number gives a time before that epoch. The function returns
/// `None` for the number of an infinite value, and when the system cannot
/// hold the time.
fn time_after_postgres_epoch(microseconds: i64) -> Option<SystemTime> {
    let microseconds = finite(microseconds)?;
    let distance = Duration::from_micros(microseconds.unsigned_abs());

    if microseconds < 0 {
        postgres_epoch().checked_sub(distance)
    } else {
        postgres_epoch().checked_add(distance)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use std::time::{Duration, SystemTime};

    use super::{
        INFINITY, MINUS_INFINITY, Timestamp, microseconds_after_postgres_epoch, postgres_epoch,
        time_after_postgres_epoch,
    };

    /// The number of microseconds from 2000-01-01 to 294250-01-01, a time
    /// that PostgreSQL keeps and that is too far from 1970 for an `i64`
    const YEAR_294250: i64 = 9_222_519_254_400_000_000;

    #[test]
    fn get_returns_the_time_of_new() {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_585_115);

        let timestamp = Timestamp::new(time).expect("the time should fit");

        assert_eq!(timestamp.get(), time);
    }

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Timestamp>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Timestamp>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Timestamp>();
    }

    #[test]
    fn microseconds_after_postgres_epoch_after_the_epoch_returns_a_positive_number() {
        let time = postgres_epoch() + Duration::from_micros(1_500_001);

        let microseconds = microseconds_after_postgres_epoch(time);

        assert_eq!(microseconds, Some(1_500_001));
    }

    #[test]
    fn microseconds_after_postgres_epoch_before_the_unix_epoch_returns_a_negative_number() {
        let time = SystemTime::UNIX_EPOCH - Duration::from_micros(1_500_001);

        let microseconds = microseconds_after_postgres_epoch(time);

        assert_eq!(microseconds, Some(-1_500_001 - 946_684_800_000_000));
    }

    #[test]
    fn microseconds_after_postgres_epoch_drops_the_part_smaller_than_a_microsecond() {
        let time = postgres_epoch() + Duration::from_nanos(1_500_001_999);

        let microseconds = microseconds_after_postgres_epoch(time);

        assert_eq!(microseconds, Some(1_500_001));
    }

    #[test]
    #[cfg_attr(windows, ignore = "the system time of Windows cannot hold this time")]
    fn microseconds_after_postgres_epoch_in_the_year_294250_returns_its_number() {
        let time = postgres_epoch() + Duration::from_micros(YEAR_294250.unsigned_abs());

        let microseconds = microseconds_after_postgres_epoch(time);

        assert_eq!(microseconds, Some(YEAR_294250));
    }

    #[test]
    #[cfg_attr(windows, ignore = "the system time of Windows cannot hold this time")]
    fn microseconds_after_postgres_epoch_with_a_time_too_far_away_returns_none() {
        let time = SystemTime::UNIX_EPOCH
            .checked_add(Duration::from_secs(10_000_000_000_000))
            .expect("the system should hold the time");

        let microseconds = microseconds_after_postgres_epoch(time);

        assert_eq!(microseconds, None);
    }

    #[test]
    #[cfg_attr(windows, ignore = "the system time of Windows cannot hold this time")]
    fn microseconds_after_postgres_epoch_with_the_time_of_infinity_returns_none() {
        let time = postgres_epoch() + Duration::from_micros(INFINITY.unsigned_abs());

        let microseconds = microseconds_after_postgres_epoch(time);

        assert_eq!(microseconds, None);
    }

    #[test]
    fn time_after_postgres_epoch_before_the_unix_epoch_returns_the_time_before_it() {
        let microseconds = -1_500_001 - 946_684_800_000_000;

        let time = time_after_postgres_epoch(microseconds);

        assert_eq!(
            time,
            Some(SystemTime::UNIX_EPOCH - Duration::from_micros(1_500_001))
        );
    }

    #[test]
    #[cfg_attr(windows, ignore = "the system time of Windows cannot hold this time")]
    fn time_after_postgres_epoch_in_the_year_294250_returns_the_time() {
        let time = time_after_postgres_epoch(YEAR_294250);

        assert_eq!(
            time,
            Some(postgres_epoch() + Duration::from_micros(YEAR_294250.unsigned_abs()))
        );
    }

    #[test]
    fn time_after_postgres_epoch_returns_the_time_after_the_epoch() {
        let time = time_after_postgres_epoch(1_500_001);

        assert_eq!(
            time,
            Some(postgres_epoch() + Duration::from_micros(1_500_001))
        );
    }

    #[test]
    fn time_after_postgres_epoch_with_infinity_returns_none() {
        let time = time_after_postgres_epoch(INFINITY);

        assert_eq!(time, None);
    }

    #[test]
    fn time_after_postgres_epoch_with_minus_infinity_returns_none() {
        let time = time_after_postgres_epoch(MINUS_INFINITY);

        assert_eq!(time, None);
    }
}
