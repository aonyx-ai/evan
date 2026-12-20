# ADR-006: Queries

## Status

Accepted

## Context

An application often needs only part of the log to answer a question. It
should be able to ask Evan for those events rather than read the whole log
and discard the rest.

The [kind][adr-003] of an event tells what happened, and its
[tags][adr-004] tell what the event is about. The writer chooses both when
it records the event. A reader needs the other half: a way to tell Evan
which kinds and tags matter to its question.

A question usually concerns a few kinds of events about one subject, such
as the bookings and releases of one seat. Some questions concern more than
one subject. Whether a passenger can book a seat depends on the history of
the seat and on the history of the passenger, and an event matters if it
belongs to either one.

## Decision

**An application describes the events that it needs with a `Query`. A
query selects events by their kinds and tags.**

A query holds a set of items. Each item is one rule, with a set of kinds
and a set of tags:

- An item matches an event that has **one of its kinds** and **all of its
  tags**. The event can have other tags too.
- A query selects an event that matches **at least one of its items**.

An event has only one kind, so the kinds of an item are alternatives. Each
tag narrows the selection, so an event must have all of them. Each item is
a rule of its own, so one matching item is enough.

For example, the query for a booking has two items, and both list the
kinds `seat.booked` and `seat.released`. One item has the tag `seat:12A`,
and the other has the tag `passenger:alice`. The query selects each booking
and release of that seat, and each booking and release for that passenger.

An item without tags matches all events of its kinds. An item without kinds
matches nothing, and a query without items selects nothing. Evan compares
the full text of each kind and tag byte for byte, as [ADR-004] describes.

The items follow the query items of the [Dynamic Consistency Boundary][dcb]
pattern.

A query only describes events. What a read with a query returns, and how
Evan uses a query when an application makes a decision, are separate
decisions.

## Alternatives

### Filter in the Application

The application could read events and keep the ones that it needs. It could
then filter by any value, such as a field of the payload. But it would read
and decode many events that it does not need, and that work grows with the
log.

### One Rule per Query

The [first `Query`][#23] was a single rule, with one set of kinds and one
set of tags. A rule requires all of its tags, so it cannot ask for the
events of the seat or of the passenger. We [added items][#42] so that a
query can hold alternatives and still require several tags together.

### One Query for Each Rule

The application could send a query for each rule and combine the results.
But two reads see the log at two different moments. The application would
also have to remove the events that both results contain, and it could not
put the results into the order of the log, because an [event][adr-003] does
not carry its place in the log.

## Consequences

- An application can ask for the events of one question, also when the
  question depends on more than one subject.
- A query selects events. It does not evaluate a rule. The application
  still reads the selected events and decides what they mean.
- A query cannot use a field of the payload, a part of a tag, or the time of
  an event. If the kinds and tags do not separate the events that it needs,
  the application has to select more events and filter them itself, or
  [record another tag][adr-004].
- An item selects only the kinds that it lists. When an application adds a
  kind, it has to add the kind to each query that should select it.

[#23]: https://github.com/aonyx-ai/evan/pull/23
[#42]: https://github.com/aonyx-ai/evan/pull/42
[adr-003]: 003-events.md
[adr-004]: 004-tags.md
[dcb]: https://dcb.events
