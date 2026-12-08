# Evan for PostgreSQL

[![Crates.io][crates-badge]][crates]
[![Documentation][docs-badge]][docs]

The `evan-postgres` crate keeps the log of [Evan] in a PostgreSQL database,
with its [`Store`].
The events and the places of the readers stay when the process stops. If the
data of your application is in the same database, you can also commit an
event together with the row that it describes. In the same way, you can
commit the place of a reader together with the rows that the reader writes.

## Open a Log

Add `evan-postgres` next to `evan`, and add SQLx with a runtime:

```sh
cargo add evan evan-postgres
cargo add sqlx@0.9 --no-default-features --features postgres,runtime-tokio
```

The crate uses SQLx 0.9. It enables no runtime and no TLS, because your
application chooses both. If your server needs TLS, enable a TLS feature of
SQLx.

```rust
use evan::{Event, Log};
use evan_postgres::{Store, migrate};
use sqlx::PgPool;

async fn record(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    migrate(&pool).await?;
    let log = Log::new(Store::new(pool));
    let opened = Event::builder()
        .kind("account.opened")
        .payload(br#"{"owner":"Ada"}"#)
        .build();
    log.append(opened).await?;
    Ok(())
}
```

Use the `PgPool` that your application has already, or open one with
`PgPool::connect(database_url).await?`. A `Log` with this store has the same
functions as a log in memory: `append`, `subscribe`, `select`, and `find`.

## Create the Tables

Let only **one** tool own the schema. Each connection must find the same
tables under the names `evan_events` and `evan_subscriptions`.

| Who Records the Migrations? | What to Call                                                                                                                                               |
| --------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Evan                        | Call [`migrate`] before you use the log. It records the applied versions and their checksums in `evan_migrations`, and it does not use `_sqlx_migrations`. |
| Your framework              | Call [`create_tables`] one time on the connection of a migration. In an open transaction, the tables and the record of your framework commit together.     |

`create_tables` writes no record for `migrate`. Thus do not call `migrate`
after it, because `migrate` then tries to create the tables a second time.
When you restore a schema dump, also restore the migration records of your
framework.

The schema is not stable yet. If a new version of the crate changes a
migration that the database has already, `migrate` returns
`SchemaMismatched`, and it does not change the tables. Use a new database
for experiments. For a database with events that you must keep, make a
backup, and plan how to move the events before you upgrade.

## Add the Columns of This Version to the Tables of 0.3.0

This version adds two columns to `evan_events`. The column `recorded_at`
keeps the time of recording of each event, and the column `metadata` keeps
its metadata. Each read selects the two columns, and each append writes the
metadata. So the tables must have the columns before the application uses
this version. Without them, each read and each append fails with the
SQLSTATE code `42703`.

If Evan records the migrations, call [`migrate`], which adds the columns. If
your framework records the migrations, run these statements in a migration
of your framework:

```sql
ALTER TABLE evan_events ADD COLUMN IF NOT EXISTS recorded_at TIMESTAMPTZ;

ALTER TABLE evan_events ALTER COLUMN recorded_at SET DEFAULT clock_timestamp();

ALTER TABLE evan_events ADD COLUMN IF NOT EXISTS metadata BYTEA NOT NULL DEFAULT '';
```

A statement that adds a column adds it only if the table does not have it. A
new database, such as the database of a test, gets the columns from
`create_tables` of this version. The migration then changes nothing there.

The two statements for `recorded_at` stay apart. If one statement adds the
column with its default, PostgreSQL writes the default into each row. Each
old event then has the time of the migration. With two statements, an event
from before the column has no time, and `RecordedEvent::recorded_at` returns
`None` for it. An application that knows the time of an old event can write
it into the column in the same migration.

One statement adds `metadata` with its default, which is the empty value.
So each event from before the column has empty metadata, as an event that
the application builds without metadata has.

The database sets the time and the empty metadata by the defaults of the
columns. So an application of the earlier version that still runs can append
after the change, and its events get a time and empty metadata. If your
framework records the migrations, you can thus run the migration before you
deploy the new version. With `migrate`, the new version adds the columns
when it starts. The earlier version cannot start after that. Its `migrate`
returns `SchemaMismatched`, because the database has a migration that it
does not know.

The column `recorded_at` can be empty in this version only. A later version
requires a time in each row, and the type of `RecordedEvent::recorded_at`
changes then.

## Commit an Event With Application Data

`Log::append` commits a transaction of its own. To save an event together
with other changes, give your open transaction to [`append_in_transaction`].
In this example, `accounts` is a table of the application:

```rust
use evan::Event;
use evan_postgres::append_in_transaction;
use sqlx::PgPool;

async fn open_account(pool: &PgPool) -> Result<(), Box<dyn std::error::Error>> {
    let opened = Event::builder()
        .kind("account.opened")
        .payload(br#"{"owner":"Ada"}"#)
        .build();
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO accounts (owner) VALUES ('Ada')")
        .execute(&mut *tx)
        .await?;
    append_in_transaction(&mut tx, opened).await?;
    tx.commit().await?;
    Ok(())
}
```

Append as the last step, and commit immediately. Each append in the database
takes the same transaction-level advisory lock, with the single `bigint` key
`1702257006`. Without the lock, an event with a lower position can commit
after a reader moved past it, and the reader never returns that event. Do
not use this key for a lock of your application, and do not insert into
`evan_events` yourself.

While your transaction holds the lock, do not await `Log::append` or
`Selection::append` on the same database. Those functions use a second
connection, which waits for your transaction, while your transaction waits
for them. Append in the same transaction, or commit first.

### Reject a Duplicate Claim

Use [`append_in_transaction_unless_selected`] when the full decision is:
record this event, unless the log holds a selected event. For example, give
the claim of a username and its query the kind `username.claimed` and the
tag `username:ada`. The function makes its check while it holds the lock of
the log. It needs an open transaction with the isolation level
`READ COMMITTED`.

- If the query selects no event, the function records the claim and returns
  `Recorded`. The commit stays with you.
- If the query selects a claim with a different id, the function records
  nothing and returns `Refused`.
- If the log holds an event with the id of the claim already, the function
  returns `Recorded`, also when the query selects an event. Thus build the
  event **before** the first attempt, and use it again for each later
  attempt. The id protects only the append, and not the other changes of
  the transaction.

If a decision depends on what earlier events contain, read the events
first. Use `Log::select` and append through its selection, or select in your
transaction, as the next section shows.

### Guard a Decision in Your Transaction

Use [`select_in_transaction`] when a decision reads earlier events, and its
event must commit together with other changes of your application. The
function reads the selected events on your connection. Decide with them,
write your changes, and append through the selection as the last step.

```rust
use evan::{AppendOutcome, Event, EventId, Kind, Query, QueryItem, Tag};
use evan_postgres::select_in_transaction;
use sqlx::PgPool;

fn bookings(flight: &Tag, subject: &Tag) -> QueryItem {
    QueryItem::builder()
        .kinds([Kind::new("seat.booked"), Kind::new("seat.released")])
        .tags([flight.clone(), subject.clone()])
        .build()
}

async fn book(
    pool: &PgPool,
    flight: Tag,
    seat: Tag,
    passenger: Tag,
    request_id: EventId,
) -> Result<bool, Box<dyn std::error::Error>> {
    let query = Query::any_of([bookings(&flight, &seat), bookings(&flight, &passenger)]);
    let booked = Event::builder()
        .id(request_id)
        .kind("seat.booked")
        .tags([flight, seat, passenger])
        .payload(b"{}")
        .build();

    loop {
        let mut tx = pool.begin().await?;
        let selection = select_in_transaction(&mut tx, &query).await?;
        let recorded_before = selection
            .events()
            .iter()
            .any(|recorded| recorded.event().id() == booked.id());
        if recorded_before {
            tx.rollback().await?;
            return Ok(true);
        }
        let mut open = 0;
        for recorded in selection.events() {
            open += if recorded.event().kind().get() == "seat.booked" { 1 } else { -1 };
        }
        if open > 0 {
            tx.rollback().await?;
            return Ok(false);
        }

        sqlx::query("INSERT INTO bookings (event_id) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(sqlx::types::Uuid::from_bytes(booked.id().to_bytes()))
            .execute(&mut *tx)
            .await?;
        match selection.append(&mut tx, booked.clone()).await? {
            AppendOutcome::Recorded => {
                tx.commit().await?;
                return Ok(true);
            }
            AppendOutcome::SelectionOutdated => tx.rollback().await?,
        }
    }
}
```

The booking has the tags `flight:123`, `seat:12A`, and `passenger:ada`. The
query has one item for the seat on the flight, and one item for the
passenger on the flight. Thus the selection holds the events of the seat and
the events of the passenger, and the decision uses the two rules.

An event can have more tags than a decision uses. Give the query an item
only for each rule of the decision, and not for each tag of the event. An
item with only the tag of the flight selects each booking of that flight.
The booking of a different seat then stops this booking.

In the example, `bookings` is a table with one row for each booking, and its
primary key is the UUID column `event_id`.

`TransactionalSelection::append` records the event in your transaction:

- If the log recorded no selected event after the read, the append records
  the booking and returns `Recorded`. The commit stays with you.
- If the log recorded one, the append records nothing and returns
  `SelectionOutdated`. Your changes can then be wrong, so roll the
  transaction back and repeat it, as the example does.
- If your transaction rolled back to a savepoint and removed an event that
  it recorded before the read, the append also returns `SelectionOutdated`.
  The selection can hold an event that the log does not hold.
- If the log holds an event with the id of the booking already, the append
  returns `Recorded`, also when the selection is outdated. Thus use the same
  id for each attempt. The example takes the id from its caller.

`Recorded` does not tell that this transaction recorded the event. An
earlier attempt can be the one that did. Thus the example first looks for
its own event in the selection. The id protects only the append, and not the
other changes of the transaction, so make these changes safe to repeat. The
example does so with `ON CONFLICT DO NOTHING`.

The append needs an open transaction with the isolation level
`READ COMMITTED`, and it holds the lock of the log until the transaction
ends.

## Read an Event by Its Id

`Log::find` returns the event with an id, or `None` if the log holds no
such event. Use [`find_on_connection`] for the same read on a connection
that your application has already:

```rust
use evan::{Event, EventId, RecordedEvent};
use evan_postgres::find_on_connection;
use sqlx::PgPool;

async fn load(pool: &PgPool, id: EventId) -> Result<Option<Event>, Box<dyn std::error::Error>> {
    let mut connection = pool.acquire().await?;
    let recorded = find_on_connection(&mut connection, id).await?;
    Ok(recorded.map(RecordedEvent::into_event))
}
```

This read is for a part of the application that kept only the id of an
event, such as a job in a queue. The job reads the event when it runs, and
`None` tells it that the event is not there.

The function needs no transaction, and it takes no lock that stops an
append. In an open transaction, it also returns an event that the
transaction recorded. It guards no decision, so decide with a selection.

## Commit a Projection With Its Place

Use `Log::subscribe` when only one reader uses a name. For workers that
share a name, use a [`TransactionalSubscription`]. Its function `advance`
locks the saved place and returns the next event that the query selects.
Write the changes for the event **on the same connection**. A rollback then
undoes the changes and the advance together.

```rust
use evan::{Kind, Query, QueryItem};
use evan_postgres::TransactionalSubscription;
use sqlx::PgPool;

async fn project_openings(pool: &PgPool) -> Result<(), Box<dyn std::error::Error>> {
    let opened = QueryItem::builder()
        .kinds([Kind::new("account.opened")])
        .build();
    let openings = TransactionalSubscription::builder()
        .name("account-openings")
        .query(Query::any_of([opened]))
        .build();

    loop {
        let mut tx = pool.begin().await?;
        let Some(recorded) = openings.advance(&mut tx).await? else {
            tx.commit().await?;
            return Ok(());
        };
        sqlx::query("INSERT INTO account_openings (event_id) VALUES ($1)")
            .bind(sqlx::types::Uuid::from_bytes(recorded.event().id().to_bytes()))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
    }
}
```

In the example, `account_openings` is a table with one row for each opening,
and its primary key is the UUID column `event_id`. `None` tells that the
reader has read each selected event. End the transaction then, so that
PostgreSQL releases the lock.

The transaction covers only the database. An effect outside the database,
such as an email, can occur a second time if the transaction rolls back
after the effect.

Workers that share a name must use an equal query. The database keeps one
place for each name, and not one place for each kind or tag. If you add a
kind to the query, the reader does not get the earlier events of that kind.
To read the log from the start, use a new name. Do not use a name with a
subscription of a log and with a `TransactionalSubscription` at the same
time.

## Storage and Errors

The database compares kinds, tags, and names of subscriptions byte by byte,
with the collation `"C"`. The index on `(kind, position)` serves a reader
that selects events by kind, in the order of the log. The GIN index on the
tags serves a selection by tag.

Use short kinds and tags, and put longer data in the payload. A kind or a
tag of 2,000 bytes or less always fits in an index entry, and PostgreSQL can
reject a longer one. PostgreSQL also rejects the NUL character in text.

`StoreUnavailable` tells that the database cannot be reached. This includes
a closed pool, and a pool that gives no connection before its timeout. If
PostgreSQL rejected a statement, the source of the error has the SQLSTATE
code:

```rust
use evan::AppendEventError;
use std::error::Error;

fn sqlstate(error: &AppendEventError) -> Option<String> {
    let driver = error.source()?.downcast_ref::<sqlx::Error>()?;
    Some(driver.as_database_error()?.code()?.into_owned())
}
```

| SQLSTATE | What It Tells and What to Do                                                                                                                               |
| -------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `25P01`  | The connection has no open transaction. Give a connection with an open transaction to a transactional append, to `select_in_transaction`, or to `advance`. |
| `40001`  | PostgreSQL could not serialize the transaction. Repeat the full transaction, and not only the failed statement.                                            |
| `40P01`  | Two transactions waited for each other. Examine the order in which your transactions take row locks and the lock of the log.                               |
| `42703`  | A column does not exist. An earlier version of the crate created the tables. Change the tables as this README tells for the new version.                   |
| `42P01`  | A table does not exist. Examine how the application creates the tables, and the `search_path` of the connection.                                           |
| `42P07`  | A table exists already. Make sure that only one tool creates the tables.                                                                                   |

If a conditional append or an append through a selection refuses the
isolation level of its transaction, Evan itself returns the error. Thus that
error has no SQLSTATE code.

## License

Copyright (c) 2026 Aonyx B.V. Licensed under either the [Apache License,
Version 2.0][apache] or the [MIT license][mit], at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

[`append_in_transaction`]: https://docs.rs/evan-postgres/latest/evan_postgres/fn.append_in_transaction.html
[`append_in_transaction_unless_selected`]: https://docs.rs/evan-postgres/latest/evan_postgres/fn.append_in_transaction_unless_selected.html
[`create_tables`]: https://docs.rs/evan-postgres/latest/evan_postgres/fn.create_tables.html
[`find_on_connection`]: https://docs.rs/evan-postgres/latest/evan_postgres/fn.find_on_connection.html
[`migrate`]: https://docs.rs/evan-postgres/latest/evan_postgres/fn.migrate.html
[`select_in_transaction`]: https://docs.rs/evan-postgres/latest/evan_postgres/fn.select_in_transaction.html
[`store`]: https://docs.rs/evan-postgres/latest/evan_postgres/struct.Store.html
[`transactionalsubscription`]: https://docs.rs/evan-postgres/latest/evan_postgres/struct.TransactionalSubscription.html
[apache]: https://www.apache.org/licenses/LICENSE-2.0
[crates]: https://crates.io/crates/evan-postgres
[crates-badge]: https://img.shields.io/crates/v/evan-postgres.svg
[docs]: https://docs.rs/evan-postgres
[docs-badge]: https://docs.rs/evan-postgres/badge.svg
[evan]: https://docs.rs/evan
[mit]: https://opensource.org/licenses/MIT
