# Evan for PostgreSQL

This crate is an event log for Evan that keeps its events in a PostgreSQL
database. It has the same contract as the log in memory of the `evan` crate.
A `Log` records events, and a `Subscription` returns them in the order of
recording. The events stay in the database when the process stops.

## Requirements

The crate uses `sqlx` 0.9 to connect to the database. It enables the
`postgres` feature of `sqlx`, and the `macros` and `migrate` features for its
migrations. It enables no runtime and no TLS, because the application chooses
both. Thus the application must enable a runtime feature of `sqlx`, such as
`runtime-tokio`. It can also enable a TLS feature, such as `tls-rustls`.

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
2. Create a `Log` with `Log::new(pool)`.
3. Call `append` on the log to record an event.
4. Call `subscribe` on the log to get a `Subscription`.
5. Call `next` on the subscription to read the events one at a time.

```rust
use evan::Event;
use evan_postgres::{Log, migrate};
use sqlx::PgPool;

async fn record_and_read(pool: PgPool) -> Result<(), Box<dyn std::error::Error>> {
    migrate(&pool).await?;
    let log = Log::new(pool);

    let event = Event::builder()
        .kind("account.opened")
        .payload(br#"{"owner":"Ada"}"#)
        .build();
    log.append(event).await?;

    let mut subscription = log.subscribe();
    while let Some(event) = subscription.next().await? {
        assert_eq!(event.kind().get(), "account.opened");
    }

    Ok(())
}
```

## Schema

The schema of the log is a set of migrations. Each migration is an SQL file in
the `migrations` directory of the crate. The crate embeds these files when it
compiles, so the application needs no file at run time.

`migrate` applies the migrations that the database does not have yet, with
the migrations of `sqlx`. The first call creates the table `evan_events`.
After an update of the crate, the next call applies the new migrations. Thus
the application can call `migrate` at each start.

`migrate` records each applied migration in the table `evan_migrations`. It
does not use `_sqlx_migrations`, the table that `sqlx` uses by default. Thus
an application can use `sqlx` for its own migrations in the same database,
and the two sets of versions do not conflict.

An application that manages the full schema itself does not call `migrate`.
It applies the statements of the files in `migrations` with its own tool.

## Reading Events

A subscription starts at the first event of the log. Each call to `next`
returns the next event, and each event comes one time.

When `next` returns `None`, the subscription has read every event that the
log holds now. This does not mean that the subscription is finished. If the
log records more events after that, a later call to `next` returns them.
`next` does not wait for new events, so the application calls it again later.

If `next` returns an error, the subscription keeps its place. The next call
reads the same event again, so the subscription does not skip an event. The
place is kept only in the memory of the process. A new subscription starts at
the first event again.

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
