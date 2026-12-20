# ADR-008: Subscriptions

## Status

Accepted

## Context

An application can build a table of booked seats from the bookings and
cancellations in the [event log][adr-002]. Once it has built the table,
it needs only the new events to keep the table up to date. A billing job
can use the same events but work through them at a different pace.

Each reader needs to know where to resume. The [first subscriptions][#8]
kept their place only in memory. Even when the log kept its events in
PostgreSQL, a restart sent each reader back to the beginning of the log.

Reading an event and finishing the work are two different things. If the
application stops between them, resuming after the last event it read
would skip unfinished work.

## Decision

**An application pulls events through a named subscription. Only an
explicit acknowledgment saves the subscription's place in the log.**

`Log::subscribe` takes a name and returns a `Subscription`. Each name
identifies one independent reader. The subscription resumes after the last
event acknowledged under that name. If there is no saved place, it starts
at the beginning of the log.

Reading an event and [saving the place][#14] are separate operations:

- `next` returns one event at a time in the order of the log. It moves the
  subscription forward in memory without changing the saved place. When
  the subscription has read every event the log holds, `next` returns
  `None` without waiting. The application can call it again later.
- `acknowledge` saves the place after the last event that `next` returned.
  One call covers all events returned since the last acknowledgment.
  The application calls it only after it has handled all of them.

The application refers to its saved place by name. It cannot read or set
the place itself. The log keeps that place for as long as it keeps the
events. A reader can therefore resume after a process restart with
PostgreSQL, but not with the in-memory store.

This gives the reader at-least-once delivery. If the application
finishes its work but stops before it acknowledges the event, the next
subscription with that name receives the event again. We prefer repeating
work to skipping it.

How several processes share a name and how an application commits its
changes together with the place are separate decisions.

## Alternatives

### Save the Place When `next` Returns

Saving the place on each read would spare the application a second call.
But only the application knows when its work is complete. Saving the place
earlier would let a restart skip an event that the application still
needs to handle.

### Let the Application Keep the Position

`next` could return a position with each event, and `subscribe` could take
that position as a starting point. The application could then save it
alongside its own data. But a [public position][#8] would tie the API to
how the log orders events. A name lets the application resume without
knowing how the store represents a position.

### Push Events to the Application

Evan could call a handler whenever an event arrives. The application
would not have to poll, but Evan would need rules for when to call the
handler again after a failure. With `next`, the application decides when
to read, when to pause, and how to recover from an error.

## Consequences

- A reader can stop at any time and resume later. It does not read the
  whole log again, and it does not skip an event. Readers with different
  names do not affect each other.
- The application must make its work safe to repeat. An [idempotent
  append][adr-005] prevents duplicate events in the log, not repeated
  processing of the same event.
- Acknowledging a batch saves writes, but a crash can cause the whole
  batch to repeat. If the application fails to handle an event, it must
  not acknowledge a later one until it has handled the earlier event.
- A failed or canceled `next` does not move the subscription. If
  `acknowledge` fails, the application can retry it without reading the
  events again.
- `None` means the subscription has caught up, not that it has ended.
  The application decides when to check for new events.
- `Log::subscribe` takes no [query][adr-006]. The application receives
  every event, including those it chooses to ignore. Subscriptions are
  older than queries, and we have had no strong use case for a filter. We
  might add one later if reading the ignored events becomes too slow.
- Only one subscription should use a name at a time. Evan [does not
  enforce this limit][#14]. Two readers can process the same events, and
  the last acknowledgment can move the saved place backward.
- To read the log from the beginning again, the application uses a new name.

[#8]: https://github.com/aonyx-ai/evan/pull/8
[#14]: https://github.com/aonyx-ai/evan/pull/14
[adr-002]: 002-append-only-event-log.md
[adr-005]: 005-idempotent-append.md
[adr-006]: 006-queries.md
