# ADR-004: Tags

## Status

Accepted

## Context

The [kind of an event][adr-003] tells a reader what happened. For example,
`seat.booked` tells a reader that someone booked a seat, but not which
seat. The thing that an event is about, such as one seat, is a subject of
the event. An application needs the events of one subject both to show its
history and to check a rule before it records a new event.

Before [Evan introduced tags][#20], a reader looking for the events of one
subject had to decode the payload of every event of the relevant kinds.
Evan cannot do that work for the reader because only the application knows
how to decode the payload.

An event can also have more than one subject. A [seat booking][#42] is
part of the history of both the seat and the passenger. The application
needs both histories to check whether the seat is free and whether the
passenger already has a seat.

So an event has to give its subjects outside the payload, where Evan can
read them.

## Decision

**An event carries a set of tags. Each tag is a text identifier that the
application chooses to describe what the event is about.**

An event can have no tags, one tag, or several tags. For example, a single
booking can carry both `seat:12A` and `passenger:alice`. The order of the
tags does not matter, and each tag counts only once.

This use of tags follows the [Dynamic Consistency Boundary][dcb] pattern.
The writer identifies the subjects of an event without assigning it to
one stream, so Evan has no streams. A reader can then select events by
the subjects that matter to a particular decision.

Evan keeps no list of known tags and assigns no meaning to any part of a
tag. The colon in `seat:12A` is a convention of the application. Evan
compares the full text of each tag byte for byte. A comparison therefore
gives the same result in every store, whatever rules a database uses by
default to compare text.

The rules for combining kinds and tags in a query and the choice of
indexes for a store are separate decisions.

## Alternatives

### Assign Each Event to One Stream

A stream groups related events when the application records them. A reader
that needs exactly that group can read the stream directly. But if the
writer groups bookings by seat, finding one passenger's bookings requires
a search across streams or a separate index. Tags let the application
find the same booking by either subject.

A stream usually holds the events of one aggregate, which is the unit that
an application keeps consistent, such as one seat. The design of the
streams is then the design of the aggregates. A common lesson from
applications that use event sourcing is that this design is hard to get
right. The boundaries of an aggregate are unclear at the start, and they
change as the application changes and as its developers learn more about
it.

A stream fixes that boundary when the application records the event. With
tags, a reader chooses the boundary when it selects events. An application
can therefore change the boundary later without changing the events that
the log already holds.

### Select Events by Their Payload

Selecting events by a field in the payload would spare the writer from
repeating a value in a tag. But Evan would need to know how to decode that
field in each format the application uses. [ADR-003] leaves the encoding
to the application.

## Consequences

- Readers can select overlapping groups of events without decoding payloads
  or storing multiple copies of an event.
- Readers can combine existing tags in new ways, but writers must supply
  the tags when they record an event. The [append-only API][adr-002] has
  no operation to add a missing tag to a recorded event.
- Evan cannot check that a tag agrees with the payload. If a writer omits
  or misspells a tag, a query that requires the intended tag will miss the
  event.
- Writers and readers must agree on spelling, case, and Unicode
  normalization. Two tags can look identical and still have different
  bytes.
- A store can reject a tag it cannot store or index. For example,
  PostgreSQL rejects the NUL character in text and can reject long index
  entries. Applications should use short identifiers as tags.

[#20]: https://github.com/aonyx-ai/evan/pull/20
[#42]: https://github.com/aonyx-ai/evan/pull/42
[adr-002]: 002-append-only-event-log.md
[adr-003]: 003-events.md
[dcb]: https://dcb.events
