//! The reader of a subscription on a connection of the store
//!
//! The reader keeps its place in memory, and it saves the place in the
//! table `evan_subscriptions` when the application acknowledges the events.
//! A new reader with the same name continues after the saved place.

use async_trait::async_trait;
use bon::Builder;
use evan::{AcknowledgeEventsError, ReadEventError, RecordedEvent, SubscriptionName};
use indoc::indoc;
use laravel::Result;
use laravel::db::Connection;

use crate::database;
use crate::event_row::{EventRow, event_columns};

/// The statement that reads the first event after a position
const SELECT_NEXT_EVENT: &str = concat!(
    "SELECT ",
    event_columns!(),
    " FROM evan_events WHERE position > $1 ORDER BY position LIMIT 1"
);

/// The statement that reads the saved place of a subscription
const SELECT_SAVED_POSITION: &str = indoc! {"
    SELECT position
    FROM evan_subscriptions
    WHERE name = $1
"};

/// The statement that saves the place of a subscription
const SAVE_POSITION: &str = indoc! {"
    INSERT INTO evan_subscriptions (name, position)
    VALUES ($1, $2)
    ON CONFLICT (name) DO UPDATE
        SET position = EXCLUDED.position
"};

/// The reader of one subscription
#[derive(Debug, Builder)]
pub(crate) struct Reader {
    /// The connection of the store
    connection: Connection,

    /// The name of the subscription
    name: SubscriptionName,

    /// The position of the last event that the reader returned, or `None`
    /// before the reader read its saved place
    #[builder(skip)]
    position: Option<i64>,

    /// The position that the next acknowledgement saves, or `None` if the
    /// reader returned no event since the last acknowledgement
    #[builder(skip)]
    unacknowledged: Option<i64>,
}

impl Reader {
    /// Returns the place of the reader, and reads the saved place at the
    /// first call
    ///
    /// # Errors
    ///
    /// Returns the error of the database if the statement fails.
    async fn position(&mut self) -> Result<i64> {
        if let Some(position) = self.position {
            return Ok(position);
        }

        let saved = self
            .connection
            .query(SELECT_SAVED_POSITION)
            .bind(self.name.get())
            .use_write_connection()
            .scalar::<i64>()
            .await?;
        let position = saved.unwrap_or(0);
        self.position = Some(position);

        Ok(position)
    }
}

#[async_trait]
impl evan::Reader for Reader {
    async fn acknowledge(&mut self) -> Result<(), AcknowledgeEventsError> {
        let Some(position) = self.unacknowledged else {
            return Ok(());
        };

        self.connection
            .query(SAVE_POSITION)
            .bind(self.name.get())
            .bind(position)
            .statement()
            .await
            .map_err(database::acknowledge_error)?;
        self.unacknowledged = None;

        Ok(())
    }

    async fn next(&mut self) -> Result<Option<RecordedEvent>, ReadEventError> {
        let position = self.position().await.map_err(database::read_error)?;
        let next = self
            .connection
            .query(SELECT_NEXT_EVENT)
            .bind(position)
            .use_write_connection()
            .select_one_as::<EventRow>()
            .await
            .map_err(database::read_error)?;
        let Some(row) = next else {
            return Ok(None);
        };

        let (position, event) = row.into_position_and_event();
        self.position = Some(position);
        self.unacknowledged = Some(position);

        Ok(Some(event))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Reader;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Reader>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Reader>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Reader>();
    }
}
