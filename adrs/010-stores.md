# ADR-010: Stores

## Status

Accepted

## Context

An application that keeps its events in a database in production may want
to run its tests in memory. Each test can then start with an empty log
without setting up a database. The test should exercise the same code
that reads and writes events in production.

At first, Evan had [two log types with the same methods][#13], one for
memory and one for PostgreSQL. A function that took the PostgreSQL log
could not take the in-memory log instead. The application had to account
for the difference even when the function only appended an event.

## Decision

**Evan provides one `Log` type. The application chooses where to keep its
events by passing a store to `Log::new`.**

A store keeps the events and the saved places of subscriptions. The `evan`
crate includes `memory::Store`, which keeps both in the current process.
Other crates can provide stores without changing `evan`.

The `evan` crate defines the interface that each store implements. This
interface, the store port, consists of three public traits:

- `Store` appends events, finds them by id, creates readers, and returns
  [selections][adr-007] for queries.
- `Reader` returns events for one [subscription][adr-008] and saves its
  place when the application acknowledges them.
- `Guard` remembers the query and the place of one selection. It checks
  the selection and appends the event in [one atomic step][adr-007].

`Log`, `Subscription`, and `Selection` each hold a trait object. A function
that takes a `Log` therefore needs no type parameter for the store. Giving
each subscription its own reader and each selection its own guard lets the
store keep its representation of a place in the log private.

Every store must keep the same promises. For example, it must preserve
the [order of the log][adr-009] and record each event id [at most
once][adr-005]. A store can evaluate a [query][adr-006] in its own way,
but it must select the same events as `Query::selects`.

Which databases Evan supports, and what a store offers outside the port,
are separate decisions.

## Alternatives

### Give Each Store Its Own Log Type

Separate types let each store offer an API tailored to its storage.
But an application that needs both stores would have to duplicate code
or define its own common interface. Each application would have to solve
the same problem.

### Make the Log Generic Over Its Store

With `Log<S>`, the compiler could resolve calls to the store without
dynamic dispatch. But functions and types that use the log would have to
choose a store or carry the type parameter themselves. We want [the
choice to stay][#13] where the application creates the log.

## Consequences

- An application can switch stores without changing code that uses only
  `Log`, `Subscription`, and `Selection`. This does not move existing
  events or saved places to the new store.
- A store can change how it represents a place or how it keeps the order
  of the log, and no application has to change.
- Tests in memory exercise the application's use of the log. They cannot
  show how a database handles concurrent writes or recovers after a restart.
- The port is part of the public API. When Evan [added `find`][#47] to
  `Store`, every implementation had to add that method.
- Calls through the port use dynamic dispatch. Evan uses `async-trait` to
  make asynchronous methods available on trait objects.

[#13]: https://github.com/aonyx-ai/evan/pull/13
[#47]: https://github.com/aonyx-ai/evan/pull/47
[adr-005]: 005-idempotent-append.md
[adr-006]: 006-queries.md
[adr-007]: 007-guarded-append.md
[adr-008]: 008-subscriptions.md
[adr-009]: 009-order-of-the-log.md
