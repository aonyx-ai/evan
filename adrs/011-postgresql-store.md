# ADR-011: PostgreSQL Store

## Status

Accepted

## Context

The [in-memory store][adr-010] loses its events when the process stops.
An application that uses the log as its record of what happened needs to
be able to read those events again after a restart.

The first application to use Evan already kept its data in PostgreSQL.
It needed to record changes to that data as events. Keeping the log in
the same database would let the application save a row and the event
that describes it together, without deploying another service.

## Decision

**PostgreSQL is the first database Evan supports. Its store lives in a
separate crate, `evan-postgres`.**

The crate implements the [store port][adr-010] using SQLx, the driver
that [the first application's framework already used][#10]. The application
passes a `PgPool` to `evan_postgres::Store::new`. It can reuse its existing
pool or open one specifically for the log. The application chooses the
asynchronous runtime and whether to enable TLS.

The store keeps the events in the table `evan_events` and the saved places
of [subscriptions][adr-008] in the table `evan_subscriptions`. These tables
can sit alongside the application's own tables. The application does not
need to run an Evan server.

How the store orders concurrent appends, participates in the application's
transactions, and manages its schema are separate decisions.

## Alternatives

### Run a Server for the Events

A dedicated event store could scale independently of the application's
database. But the application would have another service to deploy,
monitor, and back up. A single PostgreSQL transaction could no longer
commit both the application's changes and the event.

### Put the Store in the `evan` Crate

With an optional Cargo feature, applications could enable PostgreSQL in
`evan` and compile SQLx only when needed. But the core crate would still
have to expose and maintain a PostgreSQL API. A separate crate [keeps the
driver][#10] and its types out of `evan` entirely.

## Consequences

- Events and saved places survive a restart. An application that shares
  its database with the log can back them up together and [commit a row
  and its event in one transaction][#27].
- Sharing the database also means sharing its resources. A busy log
  competes with the rest of the application for storage and I/O.
- An application can use `evan` without a database driver. Applications
  that use `evan-postgres` must use a compatible version of SQLx because
  `PgPool` is part of the public API.
- An application that uses a different database driver cannot pass its
  connections to this store. One application [maintains a separate
  implementation][#80] to use the connections of its framework.
- The two crates share a minimum Rust version. Choosing SQLx 0.9 for
  `evan-postgres` [raised that minimum to Rust 1.94][#10] for both crates.

[#10]: https://github.com/aonyx-ai/evan/pull/10
[#27]: https://github.com/aonyx-ai/evan/pull/27
[#80]: https://github.com/aonyx-ai/evan/issues/80
[adr-008]: 008-subscriptions.md
[adr-010]: 010-stores.md
