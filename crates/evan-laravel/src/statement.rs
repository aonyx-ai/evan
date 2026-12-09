//! A statement whose text the crate builds at run time
//!
//! The query of Laravel takes the placeholders of PostgreSQL, such as `$1`,
//! and it cannot bind an array. A condition of the log has one placeholder
//! for each kind and for each tag. Thus the crate writes the text and
//! numbers the placeholders in the same step. Each part of the text comes
//! from the crate, and each value of the caller goes into a placeholder.

use laravel::db::{AssertSqlSafe, Connection, Query, Transaction, Value};

/// The text of a statement and the values of its placeholders
///
/// The statement adds the placeholder `$n` for the value `n`, so the numbers
/// and the values always agree.
#[derive(Debug)]
pub(crate) struct Statement {
    /// The text of the statement, with a placeholder for each value
    sql: String,

    /// The values of the placeholders, in the order of their numbers
    values: Vec<Value<'static>>,
}

impl Statement {
    /// Returns a statement that starts with the text
    pub(crate) fn new(sql: &str) -> Self {
        Self {
            sql: sql.to_owned(),
            values: Vec::new(),
        }
    }

    /// Adds text to the end of the statement
    pub(crate) fn push(&mut self, sql: &str) -> &mut Self {
        self.sql.push_str(sql);
        self
    }

    /// Adds a placeholder to the end of the statement, and keeps its value
    pub(crate) fn push_bind(&mut self, value: impl Into<Value<'static>>) -> &mut Self {
        self.values.push(value.into());
        self.sql.push('$');
        self.sql.push_str(&self.values.len().to_string());
        self
    }

    /// Adds an array of text to the end of the statement, with a placeholder
    /// for each item
    ///
    /// An empty list gives an empty array, which PostgreSQL accepts because
    /// of the cast.
    pub(crate) fn push_text_array<'i>(
        &mut self,
        items: impl IntoIterator<Item = &'i str>,
    ) -> &mut Self {
        self.push("ARRAY[");
        for (index, item) in items.into_iter().enumerate() {
            if index > 0 {
                self.push(", ");
            }
            self.push_bind(item.to_owned());
        }
        self.push("]::TEXT[]")
    }

    /// Returns a query of the statement on a connection
    pub(crate) fn on_connection(self, connection: &Connection) -> Query<'static> {
        let Self { sql, values } = self;
        let query = connection.query(AssertSqlSafe(sql));

        bind(query, values)
    }

    /// Returns a query of the statement in a transaction
    pub(crate) fn in_transaction<'t>(self, transaction: &'t mut Transaction<'_>) -> Query<'t> {
        let Self { sql, values } = self;
        let query = transaction.query(AssertSqlSafe(sql));

        bind(query, values)
    }
}

/// Binds the values to the placeholders of a query, in their order
fn bind<'q>(query: Query<'q>, values: Vec<Value<'static>>) -> Query<'q> {
    values.into_iter().fold(query, Query::bind)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::missing_panics_doc, reason = "An assertion panics by design.")]

    use super::Statement;

    #[test]
    fn implements_send() {
        fn assert_send<T: Send>() {}

        assert_send::<Statement>();
    }

    #[test]
    fn implements_sync() {
        fn assert_sync<T: Sync>() {}

        assert_sync::<Statement>();
    }

    #[test]
    fn implements_unpin() {
        fn assert_unpin<T: Unpin>() {}

        assert_unpin::<Statement>();
    }

    #[test]
    fn push_bind_numbers_the_placeholders_in_order() {
        let mut statement = Statement::new("SELECT ");

        statement.push_bind(1_i64).push(", ").push_bind(2_i64);

        assert_eq!(statement.sql, "SELECT $1, $2");
    }

    #[test]
    fn push_text_array_with_items_adds_a_placeholder_for_each() {
        let mut statement = Statement::new("");

        statement.push_text_array(["a", "b"]);

        assert_eq!(statement.sql, "ARRAY[$1, $2]::TEXT[]");
    }

    #[test]
    fn push_text_array_without_items_adds_an_empty_array() {
        let mut statement = Statement::new("");

        statement.push_text_array([]);

        assert_eq!(statement.sql, "ARRAY[]::TEXT[]");
    }
}
