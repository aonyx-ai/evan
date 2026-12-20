# ADR-007: Guarded Append

## Status

Accepted

## Context

An application can use the events in the log to decide whether to record
a new event. For example, it can read the registrations and releases of a
username to decide whether the name is free.

Even a decision based on the latest events can be out of date by the time
the application records it. Two requests can both read that the same name
is free. Each request has its own event id, so [idempotent appends][adr-005]
would still record both registrations.

The application needs to know whether anything that could change its
decision happened between the read and the append. A registration for a
different name should not force it to decide again.

## Decision

**An application can guard an append with the same [query][adr-006] it
used to read the events for a decision. The guard allows a new event only
if the log has recorded no event that the query selects since the read.**

`Log::select` returns a `Selection` with all the events that the query
selected at one moment during the call, in the order of the log. The
selection remembers the query and where the read ended. That place is
private, so the application cannot read it. The selection does not change
as the log grows.

The application makes its decision and calls `Selection::append` with the
resulting event. Evan [checks and appends in one atomic step][#24]. The
rules apply in this order:

1. If the log already holds the event id, Evan returns `Recorded` without
   changing the log. This [rule for retries][adr-005] applies even if the
   selection is now outdated.
2. If the log has recorded an event that the query selects since the read,
   Evan records nothing and returns `SelectionOutdated`.
3. Otherwise, Evan records the new event and returns `Recorded`.

`SelectionOutdated` is a value and not an error, because the application
expects it and knows what to do next.

This is the [Dynamic Consistency Boundary][dcb] pattern. The application
chooses which events can invalidate each decision by choosing its query.
Events outside that query do not invalidate the selection.

How a store makes the check and append atomic, and how an application
uses a guard in its own database transaction, are separate decisions.

## Alternatives

### Decide With a Copy of the State

A reader could maintain a table that answers the question with one lookup.
But the reader can fall behind the log. Even if the table is up to date at
the time of the lookup, another request can still record an event before
the application appends its own.

### Keep the Rule Outside the Log

An application can enforce a rule with a unique constraint or by locking a
table in its own database. But it must then keep that table in sync with
the log, even when [all the information it needs][#40] is already in the
events. The log is then no longer the only place that decides.

### Append Only When the Query Selects Nothing

If a username can never be reused, the log need only check that no
registration exists. But [a check for absence][#43] cannot tell whether
the name is free again. A release does not remove the earlier registration.
The application needs to read both events to decide.

## Consequences

- An application can keep a rule with the log alone. It needs no state
  outside the log to decide, and none to detect a conflict.
- After `SelectionOutdated`, the application must read the events again and
  reconsider its decision. Retrying the same selection cannot make it
  current.
- After a timeout, the application can retry the same event with the same
  id through the same selection. If the first attempt succeeded, the retry
  returns `Recorded` even if that first append made the selection outdated.
- The query must cover every event that could change the decision. For
  two competing registrations, each request's query must select the
  other's event. Otherwise both can succeed. If the query is too broad,
  unrelated events can force the application to decide again.
- Every writer that can violate the rule must use the guard. `Log::append`
  does not check whether a selection is still current.
- `Log::select` loads all selected events into memory on each call. The
  cost of deciding again grows with the number of selected events.

[#24]: https://github.com/aonyx-ai/evan/pull/24
[#40]: https://github.com/aonyx-ai/evan/issues/40
[#43]: https://github.com/aonyx-ai/evan/pull/43
[adr-005]: 005-idempotent-append.md
[adr-006]: 006-queries.md
[dcb]: https://dcb.events
