# ADR-012: Write Lock

## Status

Accepted

## Context

The [PostgreSQL store][adr-011] uses a sequence to assign each event a
position. A [subscription][adr-008] asks for the next event after its
current place. To keep the [order of the log][adr-009], the store must
ensure that no event becomes visible behind a reader.

[A sequence alone cannot do this][#10]. PostgreSQL assigns positions
when transactions insert rows, not when they commit. Without coordination,
the following can happen:

1. A transaction inserts an event at position 7 but stays open.
2. Another transaction inserts an event at position 8 and commits.
3. A reader sees the event at position 8 and saves its place there.
4. The first transaction commits. The reader now asks for events after
   position 8 and never sees the event at position 7.

A [guarded append][adr-007] also needs to exclude competing writes. Once
it has checked that its selection is still complete, no other transaction
may record an event that the query selects before the append commits.

## Decision

**Every append in `evan-postgres` takes the same exclusive advisory lock.
PostgreSQL holds the lock until the transaction commits or rolls back.**

This write lock has been part of the store [since its first
version][#10]. An append takes the lock before it inserts its event. A
second transaction therefore waits before it gets a position, not just
before it commits, and appends run one at a time. A reader can safely pass
a gap left by a rollback because no transaction can later commit an event
in that gap.

When Evan [added guarded appends][#24], it reused the same lock. A guarded
append takes the lock before checking the selection. Plain appends must
take it too: even an event written without a guard can invalidate another
writer's selection.

The lock stops other writers, but it does not refresh the waiting
transaction's view of the log. At `READ COMMITTED`, each statement sees
what was committed when it began. The store therefore takes the lock in
one statement and checks or inserts in the next. The second statement
sees events committed during the wait. An append therefore depends on the
isolation level of its transaction:

- When the store opens the transaction, it [sets `READ COMMITTED`][#31].
  With a stricter database default, a retry could miss an event committed
  during the wait and fail instead of [reporting success][adr-005].
- In an [application's transaction][#27], an append that checks a query
  or a selection requires `READ COMMITTED`. A plain append accepts other
  levels, but at stricter levels the application may need to retry the
  whole transaction.

## Alternatives

### Wait for a Gap to Fill

A gap can mean that a transaction rolled back or that it has not yet
committed. Waiting forever would stop the reader at the first permanent
gap. A [fixed timeout][#75] lets the reader continue, but a transaction
can stay open longer than the timeout. The reader can still miss an event.

### Stop Readers at a Watermark

Writers could take positions concurrently if readers knew how far they
could safely read. A watermark marks the last position before the lowest
position an open transaction might still commit. In the example, the
reader would stop at 6 until the transaction holding 7 ends.

This lets unrelated writers proceed, but one open transaction can hold up
every reader. Guarded appends also need a separate way to exclude competing
writes. In the later [investigation into write throughput][#74], we
[chose to pursue a watermark and locks per tag][#104]. The single write
lock remains in use until that replacement is ready.

## Consequences

- Readers neither take the write lock nor track open transactions. The
  same lock protects the order of the log and the check of a guarded
  append.
- Even writers appending unrelated events wait for each other. One slow
  commit delays every other writer. In a [load test with 50 writers][#86],
  the store reached 105 to 109 appends per second at a round trip of 2 ms,
  but only 64 at 5 ms.
- When the application owns the transaction, returning from the append
  does not release the lock. The application should append last and commit
  immediately. Taking a row lock after the write lock can deadlock with a
  transaction that takes the same locks in the opposite order.
- An advisory lock works only if writers cooperate. Applications must not
  insert directly into `evan_events` or reuse Evan's advisory lock key
  (`1702257006`, a single `bigint`) for their own locks.

[#10]: https://github.com/aonyx-ai/evan/pull/10
[#24]: https://github.com/aonyx-ai/evan/pull/24
[#27]: https://github.com/aonyx-ai/evan/pull/27
[#31]: https://github.com/aonyx-ai/evan/pull/31
[#74]: https://github.com/aonyx-ai/evan/issues/74
[#75]: https://github.com/aonyx-ai/evan/issues/75
[#86]: https://github.com/aonyx-ai/evan/issues/86
[#104]: https://github.com/aonyx-ai/evan/issues/104
[adr-005]: 005-idempotent-append.md
[adr-007]: 007-guarded-append.md
[adr-008]: 008-subscriptions.md
[adr-009]: 009-order-of-the-log.md
[adr-011]: 011-postgresql-store.md
