# ADR-013: Application Transactions

## Status

Accepted

## Context

An application that opens an account may need to insert a row and record
`account.opened` together. With the [PostgreSQL store][adr-011],
`Log::append` opens and commits its own transaction. Even if the log and
the row are in the same database, a failure between two commits can leave
one without the other.

A reader that builds a table from events faces the same problem. If it
commits the changes to the table and stops before it [acknowledges the
event][adr-008], it can apply the event twice. If it acknowledges first,
it can skip work that never committed. An application that runs several
instances also has [more than one process][#15] that reads under the same
name, and each of them handles every event.

In both cases, the application knows which changes belong together. It
needs a way to include the log in the transaction it already owns.

## Decision

**The PostgreSQL store can append events and advance subscriptions in a
transaction that the application opens, commits, or rolls back.**

`evan-postgres` provides these operations [outside the store port][#15].
They borrow the application's SQLx connection (`&mut PgConnection`).
The application opens a transaction and uses the same connection for the
log and its own changes. A connection alone does not prove that a
transaction is open, so the store checks this at run time. It neither
commits nor rolls back the application's transaction.

### Record an Event

The application chooses the operation according to what it needs to check:

- `append_in_transaction` [appends an event][#27] without a condition.
  If the log already holds the id, it leaves the original event unchanged.
- `append_in_transaction_unless_selected` checks whether a [query][adr-006]
  selects any event, including one written earlier in the same transaction.
  For a new id, it returns `Refused` if the query selects an event and
  records the new event otherwise.
- `select_in_transaction` returns a `TransactionalSelection` for a decision
  that depends on the contents of earlier events. The application must
  call [`TransactionalSelection::append`][#43] in the same transaction.
  For a new id, the guard returns `SelectionOutdated` if the query selects
  an event recorded since the read, even by the same transaction.

Both conditional operations check the [event id][adr-005] before reporting
a conflict. If the log already holds the id, they return `Recorded` without
inserting another event. `Recorded` does not mean the transaction committed.

The transaction can read its own inserts. Other connections cannot see
them until commit. A rollback discards those inserts. The separate
[`find_on_connection`][#47] lookup uses the caller's connection but does
not require an open transaction.

The two conditional appends require [`READ COMMITTED`][adr-012]. The
plain append, the selection read, and the subscription advance do not
enforce that isolation level.

### Advance a Subscription

Unlike a [subscription created by `Log::subscribe`][adr-008], a
`TransactionalSubscription` takes a name and a query. Each call to
`advance` locks the saved place for that name and returns the next event
the query selects. It moves the place to that event in the transaction.
If there is no such event, it returns `None` without moving the place.
The transaction still holds the lock. Several processes can therefore
advance the same name, one after another.

The application handles the event on the same connection. Committing saves
both its changes and the new place. There is no separate acknowledgment.
Rolling back undoes both, so a later call can return the event again.

## Alternatives

### Commit the Event Separately

The application could save a pending event alongside its changes and have
a worker append it later. This also works when the log lives in another
database, but the application must track pending events and retry failed
deliveries. A reader cannot see the event in the log until the worker
appends it.

### Add Transactions to the Store Port

The [store port][adr-010] could define a common transaction type. But the
application needs to use the transaction its database driver or framework
already opened. A common type would have to accommodate different drivers
and stores that have no database connection at all.

## Consequences

- An application can commit a row and its event together. A test can
  [roll back both][#27] without leaving events for the next test.
- A reader can commit its changes and its place together. Its table then
  holds the changes of each event once, also when several processes
  advance the same name.
- `Refused` and [`SelectionOutdated`][adr-007] are outcomes, not rollback
  commands. The application must undo any changes that depended on an
  unsuccessful append. After `SelectionOutdated`, it must read and decide
  again before retrying.
- If the outcome of a commit is unknown, retrying the same event with the
  same id protects only the append. Other writes in the transaction must
  also be safe to repeat.
- A framework may use a savepoint for a nested transaction. Rolling back
  to it can remove the event at the place where a selection ended. The
  [guard treats that selection as outdated][#43] even if the query did
  not select the removed event.
- Work on another connection that needs the new event must wait for the
  outermost commit. Releasing a savepoint is not a commit. A rollback
  cannot undo an external effect, such as sending an email.
- Each `advance` returns at most one event. An application can commit
  after each event or advance several times in one transaction. A rollback
  undoes every advance in that transaction, not just the last one. A
  reader that commits after each event keeps its earlier work if the next
  event fails.
- Processes that share a name must use the same query. Only one
  transaction can advance that name at a time. A subscription created by
  `Log::subscribe` uses the same saved place without this coordination, so
  the two kinds of subscription must not use the same name concurrently.
- The [write lock][adr-012] normally lasts from the first append until the
  transaction ends. Each additional round trip while the application holds
  the lock makes other writers wait longer. The application should append
  last and commit promptly.
- Code that uses these functions depends on PostgreSQL and SQLx. It cannot
  run with the [in-memory store][adr-010]. A framework that exposes only
  its own transaction type needs a store that accepts that type.

[#15]: https://github.com/aonyx-ai/evan/pull/15
[#27]: https://github.com/aonyx-ai/evan/pull/27
[#43]: https://github.com/aonyx-ai/evan/pull/43
[#47]: https://github.com/aonyx-ai/evan/pull/47
[adr-005]: 005-idempotent-append.md
[adr-006]: 006-queries.md
[adr-007]: 007-guarded-append.md
[adr-008]: 008-subscriptions.md
[adr-010]: 010-stores.md
[adr-011]: 011-postgresql-store.md
[adr-012]: 012-write-lock.md
