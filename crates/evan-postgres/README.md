# Evan for PostgreSQL

This crate is a store for Evan that keeps the events of a log in a PostgreSQL
database. The application gives the `Store` to the `Log` of the `evan` crate.
The log then records events in the database, and a `Subscription` returns
them in the order of recording. The events stay in the database when the
process stops.

## Requirements

The crate uses `sqlx` 0.9 to connect to the database. It enables the
`postgres` feature of `sqlx`, the `macros` and `migrate` features for its
migrations, and the `uuid` feature for the id of an event. It enables no
runtime and no TLS, because the application chooses both. Thus the
application must enable a runtime feature of `sqlx`, such as `runtime-tokio`.
It can also enable a TLS feature, such as `tls-rustls`.

```toml
[dependencies]
evan = "0.1.0"
evan-postgres = "0.1.0"
sqlx = { version = "0.9.0", features = ["postgres", "runtime-tokio"] }
```

## Usage

The application creates a pool of connections with `sqlx`. Then it does
these steps:

1. Call `migrate` with the pool to create or update the schema.
2. Create a `Log` with `Log::new(Store::new(pool))`.
3. Call `append` on the log to record an event.
4. Call `subscribe` on the log with a name to get a `Subscription`.
5. Call `next` on the subscription to read the events one at a time.
6. Call `acknowledge` on the subscription after the application handled the
   events.

```rust
use evan::{Event, Log};
use evan_postgres::{Store, migrate};
use sqlx::PgPool;

async fn record_and_read(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    migrate(&pool).await?;
    let log = Log::new(Store::new(pool));

    let event = Event::builder()
        .kind("account.opened")
        .payload(br#"{"owner":"Ada"}"#)
        .build();
    log.append(event).await?;

    let mut subscription = log.subscribe("accounts");
    while let Some(event) = subscription.next().await? {
        assert_eq!(event.kind().get(), "account.opened");
        subscription.acknowledge().await?;
    }

    Ok(())
}
```

## Schema

The schema of the log is a set of migrations. Each migration is an SQL file in
the `migrations` directory of the crate. The crate embeds these files when it
compiles, so the application needs no file at run time.

`migrate` applies the migrations that the database does not have yet, with
the migrations of `sqlx`. The first call creates the tables `evan_events` and
`evan_subscriptions`. After an update of the crate, the next call applies the
migrations that the update added. Thus the application can call `migrate` at
each start.

The table `evan_events` has two indexes for the readers that select events.
One index is on the tags of an event. The other index is on the kind and the
position. PostgreSQL can use them when a reader selects events by kind or by
tag. Then a reader that selects few events does not read the full table.
PostgreSQL chooses for each statement if it uses an index. Each append also
writes to these indexes.

An index limits the size of a kind and of a tag. A text of 2,000 bytes or
less always fits. PostgreSQL can reject a longer text, and the append then
fails. Thus use short identifiers as kinds and tags, and put longer data in
the payload.

Before the first release, the schema can change without a migration from the
earlier version. Then `migrate` returns the error `SchemaMismatched` for a
database that an earlier version created. Create this database again.

`migrate` records each applied migration in the table `evan_migrations`. It
does not use `_sqlx_migrations`, the table that `sqlx` uses by default. Thus
an application can use `sqlx` for its own migrations in the same database,
and the two sets of versions do not conflict.

An application that manages the full schema itself does not call `migrate`.
It applies the statements of the files in `migrations` with its own tool.

## Reading Events

A subscription has a name, and the database keeps one place for each name in
the table `evan_subscriptions`. A subscription continues at the place that is
saved under its name. If no place is saved, it starts at the first event of
the log. Each call to `next` returns the next event.

When `next` returns `None`, the subscription has read every event that the
log holds now. This does not mean that the subscription is finished. If the
log records more events after that, a later call to `next` returns them.
`next` does not wait for new events, so the application calls it again later.

If `next` returns an error, the subscription keeps its place. The next call
reads the same event again, so the subscription does not skip an event.

`next` moves the place only in the memory of the process. `acknowledge` saves
the place in the database. A later subscription with the same name then
continues after the acknowledged events, also in a different process. If the
process stops before the acknowledgment, the next subscription returns the
same events again. Thus the application must accept an event that it has
handled before.

Use each name in only one process at a time. Two subscriptions with the same
name each save their own place, so the last acknowledgment replaces the
other. If several processes read with the same name, use a
`TransactionalSubscription`.

## Reading Events in a Transaction

A `TransactionalSubscription` is a name and a `Query` of the `evan` crate.
Its function `advance` runs in a transaction of the application. It locks the
place of the name, returns the next event that the query selects, and moves
the place. Several processes can advance the same name.

A query is a list of kinds and a list of tags. It selects an event if the
kind of the event is in the list of kinds, and the event has each tag in the
list of tags. The list of tags is optional. Without tags, the query selects
the events of its kinds with any tags.

The database compares kinds, tags, and names of subscriptions byte by byte.
Their columns have the collation `C`, so the collation of the database does
not change which texts are equal.

```rust
use evan::{Kind, Query};
use evan_postgres::TransactionalSubscription;
use sqlx::PgPool;

async fn count_open_accounts(pool: &PgPool) -> Result<(), Box<dyn std::error::Error>> {
    let query = Query::builder()
        .kinds([Kind::new("account.opened"), Kind::new("account.closed")])
        .build();
    let subscription = TransactionalSubscription::builder()
        .name("open-accounts")
        .query(query)
        .build();

    loop {
        let mut transaction = pool.begin().await?;
        let Some(event) = subscription.advance(&mut transaction).await? else {
            return Ok(());
        };

        let change = if event.kind().get() == "account.opened" { 1 } else { -1 };
        sqlx::query("UPDATE statistics SET open_accounts = open_accounts + $1")
            .bind(change)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
    }
}
```

The commit saves the new place together with the changes that the application
made for the event. Thus the committed data contains the changes of each
event one time.

A rollback returns the place to its value before the transaction, so a later
call returns the same events again. Thus the code that handles an event can
run more than one time. A rollback does not undo an effect outside the
database, such as a request to a different service.

The lock stays until the transaction ends. A second transaction that advances
the same name waits for the first one. Then it continues after the events
that the first one committed. Commit after one event or after a small number
of events, so that the lock and the connection are free again quickly.
Advance only one name in a transaction, so that two transactions cannot wait
for each other.

`advance` needs an open transaction on the connection. Without one,
PostgreSQL rejects the first statement of `advance`. Then `advance` returns
an error and changes nothing in the database.

The database keeps one place for a name, not one place for each kind or tag.
Thus give the full list of kinds that the reader handles, and use an equal
query for a name in each process. If the query changes later so that it
selects more events, the subscription does not return the new events that
are before its place. To read these events, use a new name.

Do not use a name with a `TransactionalSubscription` and with a subscription
of a log at the same time.

## Guarding a Decision

`select` on the log returns the events that a `Query` selects as a
`Selection`. It reads them with two statements on one connection, and it
opens no transaction. The selection keeps the position where the read ended.

`append` on the selection opens a transaction and takes the advisory lock of
the log. Then one statement makes the check and the insert. It records the
event only if the table holds no selected event after the position of the
selection. If not, `append` returns `SelectionOutdated` and records nothing.
The lock stops each other append until the commit, so no selected event can
come between the check and the insert.

The transaction of this append sets the isolation level `READ COMMITTED`
itself. Thus the check is correct with each default level of the database.

If the table already holds the id of the event, `append` returns `Recorded`,
also when the selection is outdated. Thus the application can append the same
event again through the same selection after an error.

The check depends on the advisory lock, which each append of this crate
takes. A statement of the application that inserts into `evan_events` itself
does not take the lock. Thus record each event through the log.

## Errors

`append`, `select`, `next`, and `acknowledge` return the errors of the `evan`
crate.
The variant `StoreUnavailable` means that the database cannot be reached, or
that the pool has no open connection. A later call can succeed. The variant
`StoreFailed` is each other fault.

`advance` returns an `AdvanceSubscriptionError`, which has the same two
variants.

The source of an error is the error of `sqlx`. If PostgreSQL rejected a
statement, this error contains the diagnostic of the server, with its
SQLSTATE code. For example, the code `42P01` tells that a table does not
exist. Usually, the application did not call `migrate`.

PostgreSQL does not accept the NUL character in text. Thus `append` fails
for an event whose kind or tag contains this character.

PostgreSQL also rejects a kind or a tag that is too long for its index. The
source of the error then has the code `54000`. A kind or a tag of 2,000 bytes
or less always fits.

## Order of Events

The log is one sequence of events, in the order of recording. Each
subscription returns the events in this order. This is also true when several
processes append to the same database at the same time.

The table gives each event a position from a sequence. A sequence alone does
not give this order. Two transactions can commit in the opposite order of
their positions. Then a reader can see a higher position first, move past the
lower one, and never read it.

To prevent this, `append` takes a PostgreSQL advisory lock in its
transaction. The lock stays until the transaction commits or rolls back. Thus
only one append records an event at a time, and a position never becomes
visible before a lower one. This limits the appends of all processes to one
at a time.

A failed append rolls back and leaves a gap in the positions. A subscription
reads the next higher position, so a gap has no effect on the order.

If the connection fails while the database commits, the append returns an
error, but the database can contain the event. To make sure, append the same
event again. The table has a unique constraint on the id of an event, so the
database does not record the same event two times.

## Advisory Lock Key

`append` takes the transaction-level advisory lock with the single `bigint`
key `1702257006` (`0x6576616E`, the ASCII text `evan`).

The application must not use this key for its own advisory locks in the same
database. A lock on this key stops each append until the lock is released.
The keys of the advisory locks with two `integer` values are a different set,
so they do not conflict with this key.

## License

Copyright (c) 2026 Aonyx B.V.

Licensed under either of

- Apache License, Version 2.0 (<http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license (<http://opensource.org/licenses/MIT>)

at your option.

## Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
