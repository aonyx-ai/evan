# ADR-009: Order of the Log

## Status

Accepted

## Context

The meaning of an event often depends on the events before it. A seat that
was booked and then released is free. A seat that was released and then
booked is taken. An application that reads the same two events in a
different order comes to a different result.

Several parts of an application can append at the same time, and each one
uses its own clock for the [time of recording][adr-003]. So the events do
not arrive with an order that all readers would agree on.

A reader also relies on its place in the log. A [subscription][adr-008]
continues after its place, and a [guard][adr-007] checks only the events
after the place where its read ended. Both are correct only if every event
that the log records later comes after that place. That events [do not
change][adr-002] after they are recorded is not enough.

## Decision

**The log keeps its events in one order, the order in which it recorded
them. Each new event goes to the end of the log, and every reader gets the
events in this order.**

If two appends run at the same time, the log records one of them first.
The log decides which one, and the choice is the same for every reader.

The log never records an event before a place that a reader has already
reached. A reader that has read up to a place has therefore read every
event before that place, and each later event comes after it.

The order is the order of recording, and not the order in which things
happened. Evan does not sort the events by their [time of
recording][adr-003], and that time can go backward along the log.

How a store keeps this order while several writers append is a separate
decision.

## Alternatives

### Order the Events by Their Time

The log could return the events sorted by their time of recording. The
order would then match the clocks of the application. But an event with an
earlier time can arrive after a reader has passed that time, and the
reader would never get it. Two events can also have the same time.

### Keep an Order Only for Each Tag

The log could order only the events that share a [tag][adr-004]. Writers
with different tags would then not have to wait for each other. But a
[query][adr-006] can select events with different tags, and a subscription
reads every event. Two readers could combine the same events in different
ways. A place in the log would also need one part for each tag.

### Let a Reader Miss an Event in a Rare Case

Some event stores let writers append without coordination. A reader that
sees a gap waits for a fixed time and then continues. Writers are faster
this way, but a transaction can stay open for longer than the wait, and
[its event is then lost][#75] for that reader. For Evan, [the order of the
log comes before its speed][#74]. A design that can make a reader skip an
event is not a candidate.

## Consequences

- One place describes everything that a reader has read. Subscriptions and
  guards build on this.
- Two readers that handle the same events get the same result. A table that
  the application builds again from the log equals the first one.
- Every store has to put concurrent appends into one order, also when they
  come from different processes. Writers have to coordinate, and this
  limits how fast the log can record events.
- The order tells nothing about when something happened. An application
  that needs that time for a decision cannot derive it from the order.
- An event that the application records late goes to the end of the log.
  An import of older events does not put them at their historical place.

[#74]: https://github.com/aonyx-ai/evan/issues/74
[#75]: https://github.com/aonyx-ai/evan/issues/75
[adr-002]: 002-append-only-event-log.md
[adr-003]: 003-events.md
[adr-004]: 004-tags.md
[adr-006]: 006-queries.md
[adr-007]: 007-guarded-append.md
[adr-008]: 008-subscriptions.md
