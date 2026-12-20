# ADR-005: Idempotent Append

## Status

Accepted

## Context

An application records an [event][adr-003] in the [log][adr-002] with
`Log::append`. If the log keeps its events in a database and the connection
breaks before the application receives a reply, the application cannot tell
whether the database committed the event. The same uncertainty arises if
the application stops waiting after a timeout.

If the application does not try again, it risks losing the event. Before
[events had ids][#16], trying again risked recording the event twice.
The application needs a way to retry an append without first finding out
what happened to the previous attempt.

## Decision

**`Log::append` is idempotent. The log records at most one event with a
given id.**

If the id of an event is new to the log, the log records the event. If the
log already holds an event with that id, it keeps the first event unchanged,
even if the contents differ. Both cases return `Ok(())`.

Success tells the application that the log holds an event with that id.
It does not tell the application which attempt recorded it. An error or a
timeout does not prove that the log recorded nothing.

Only the id determines whether an event is a duplicate. Appends that
depend on a selection of events and appends in a transaction of the
application are separate decisions.

## Alternatives

### Let Readers Handle Duplicates

The log could record every attempt. Each reader that needs to count an
event only once would then have to remember which ids it had seen. A
single check on append keeps duplicate events out of the log for all
readers.

### Compare the Contents of Events

The log could treat two events with the same kind and payload as one
event. An event would then need no id for this purpose. But two things that
happened can have the same contents, such as two deposits of the same
amount into the same account, and the log would discard the second deposit.
Only the application knows whether an event is new or a retry, and it tells
the log by the id.

### Report a Repeated Id as an Error

An error could alert the application when it accidentally reuses an id.
But the same error would also occur when a retry confirms that the first
attempt succeeded. Every caller that retries would have to treat that
error as success.

The log also cannot tell the two cases apart by the contents of the events.
A retry that builds the event again gets a new [time of recording][adr-003]
by default, so its contents differ from those of the first attempt.

## Consequences

- An application can retry with a clone of the event. If it rebuilds the
  event, it must supply the original id. Otherwise, the [event
  builder][adr-003] generates a new id and the log treats the retry as a
  new event.
- If the application accidentally gives two different events the same id,
  it loses the second event without an error.
- Each store must check the id and record the event in one atomic step.
  Otherwise, two concurrent attempts could both see a new id and both
  record the event.
- The guarantee applies to the events in the log. It does not prevent a
  reader from processing the same event more than once.

[#16]: https://github.com/aonyx-ai/evan/pull/16
[adr-002]: 002-append-only-event-log.md
[adr-003]: 003-events.md
