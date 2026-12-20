# ADR-002: Append-Only Event Log

## Status

Accepted

## Context

Evan is an event log that a Rust application embeds. The application appends
events to the log, and it reads them back later. Evan has to decide how to
store the events, and which API the application gets to work with them.

A log grows for as long as the application runs. A part of the application
that reads the log, such as a job that builds a report, should not have to
read the whole log every time it runs. Such a reader should be able to keep
its place in the log and continue from there.

A reader can do that only if it can rely on the part of the log that it has
already read. So before we design how an application appends and reads
events, we need to decide what can happen to an event after it has been
recorded.

## Decision

**The event log of Evan is append-only.**

The only write is an append, which adds new events to the log. Evan offers no
operation to edit or delete an event that the log already holds. A reader
therefore does not need to check the events that it has already read for
changes. The log has worked this way since its [first version][#8].

Append-only describes the API of Evan. It is not a guarantee of immutable
storage. Evan does not prevent changes to stored events outside its API, such
as changes made directly in the database.

This ADR decides nothing else about the log. How Evan stores the events, how
it orders them, and how an application reads them are subjects of later ADRs.

## Alternatives

### Guarantee Immutable Storage

An immutable log gives an application a permanent record of its history. A
reader can rely on that history, and an application can use it for an audit.

But a log that is perfectly immutable is not practical for most
applications. An application that records personal or other sensitive data
might need to remove that data later. We defer the design of how Evan
handles sensitive data to a later ADR. Until then, we do not want to make a
guarantee that this design might have to break.

### Edit or Delete Events Through Evan

Evan could offer operations to edit or delete recorded events. But a reader
that has already processed an event would not learn of the change from the
events after its place. Evan would need a way to report changes to earlier
events as well as new events.

## Consequences

- A reader can keep its place and continue from there without reading the
  whole log again.
- The application corrects the past by recording a new event. For example,
  it records a cancellation instead of deleting a booking.
- An application that changes stored events outside the API is responsible
  for the effect on its readers. Evan does not tell readers about such a
  change.
- Evan has no way yet to remove sensitive data from the log. A later ADR has
  to decide how Evan handles such data.

[#8]: https://github.com/aonyx-ai/evan/pull/8
