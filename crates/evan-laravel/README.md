# Evan for Laravel

[![Crates.io][crates-badge]][crates]
[![Documentation][docs-badge]][docs]

The `evan-laravel` crate keeps the log of [Evan] in the PostgreSQL database
of a [Laravel for Rust][laravel] application. It uses the connections and
the transactions of Laravel, so an event commits together with the rows of
the application. In the same way, a projection commits its rows together
with its place in the log.

The crate uses the same tables as `evan-postgres`. Use it in place of
`evan-postgres` in an application that has its database through Laravel.
Laravel has its own driver for PostgreSQL, so `evan-postgres` cannot join a
transaction of Laravel.

## Add the Crate

Add `evan-laravel` next to `evan`:

```sh
cargo add evan evan-laravel
```

The crate uses `laravel-rust-database` 0.3 with the feature
`database-postgres`. The types of `laravel::db` are the same types, so give
the connections and the transactions of your application to the crate.

## Create the Tables

Call [`create_tables`] in a migration of Laravel. The tables then commit
together with the record of the migration:

```rust,no_run
use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    evan_laravel::create_tables(tx).await?;
    Ok(())
}
```

The crate keeps no record of the migrations, because Laravel keeps it. A
database whose tables `evan-postgres` created has the same tables. It needs
no new migration if it has the columns `recorded_at` and `metadata` of Evan
0.4. The README of `evan-postgres` gives the statements that add them.

## Commit an Event With Application Data

Give an open transaction to [`append_in_transaction`]. The event then
commits with the other changes of the transaction, or it rolls back with
them:

```rust,no_run
use evan::Event;
use evan_laravel::append_in_transaction;
use laravel::db::Connection;

async fn open_account(connection: &Connection) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let opened = Event::builder()
        .kind("account.opened")
        .payload(br#"{"owner":"Ada"}"#)
        .build();
    let mut transaction = connection.begin().await?;
    transaction
        .query("INSERT INTO accounts (owner) VALUES ('Ada')")
        .insert()
        .await?;
    append_in_transaction(&mut transaction, opened).await?;
    transaction.commit().await?;
    Ok(())
}
```

Each append takes the lock of the log, and the lock stays until the
transaction ends. Thus end the transaction soon.

The crate has the same functions for a decision in a transaction:

| Function                                  | Use                                                                                  |
| ----------------------------------------- | ------------------------------------------------------------------------------------ |
| [`append_in_transaction_unless_selected`] | Record a fact that the log must hold only one time, such as the claim of a username. |
| [`select_in_transaction`]                 | Read the events of a decision, and record its event only if no new event came.       |
| [`find_in_transaction`]                   | Read the event with an id, as the transaction sees the log.                          |
| [`TransactionalSubscription`]             | Move the place of a projection in the transaction that writes its rows.              |

A check of the log needs the isolation level `READ COMMITTED`, which is the
default of PostgreSQL.

## Open a Log

The [`Store`] gives a log with the same functions as a log in memory:
`append`, `find`, `select`, and `subscribe`. Each append of the store runs
in a transaction of the store:

```rust,no_run
use evan::{Event, Log};
use evan_laravel::Store;
use laravel::db::Connection;

async fn record(connection: Connection) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let log = Log::new(Store::new(connection));
    let opened = Event::builder()
        .kind("account.opened")
        .payload(br#"{"owner":"Ada"}"#)
        .build();
    log.append(opened).await?;
    Ok(())
}
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE] or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT] or <http://opensource.org/licenses/MIT>)

at your option.

[`append_in_transaction`]: https://docs.rs/evan-laravel/latest/evan_laravel/fn.append_in_transaction.html
[`append_in_transaction_unless_selected`]: https://docs.rs/evan-laravel/latest/evan_laravel/fn.append_in_transaction_unless_selected.html
[`create_tables`]: https://docs.rs/evan-laravel/latest/evan_laravel/fn.create_tables.html
[`find_in_transaction`]: https://docs.rs/evan-laravel/latest/evan_laravel/fn.find_in_transaction.html
[`select_in_transaction`]: https://docs.rs/evan-laravel/latest/evan_laravel/fn.select_in_transaction.html
[`store`]: https://docs.rs/evan-laravel/latest/evan_laravel/struct.Store.html
[`transactionalsubscription`]: https://docs.rs/evan-laravel/latest/evan_laravel/struct.TransactionalSubscription.html
[crates]: https://crates.io/crates/evan-laravel
[crates-badge]: https://img.shields.io/crates/v/evan-laravel.svg
[docs]: https://docs.rs/evan-laravel
[docs-badge]: https://img.shields.io/docsrs/evan-laravel
[evan]: https://crates.io/crates/evan
[laravel]: https://laravel.com/rust
[license-apache]: https://github.com/aonyx-ai/evan/blob/main/LICENSE-APACHE
[license-mit]: https://github.com/aonyx-ai/evan/blob/main/LICENSE-MIT
