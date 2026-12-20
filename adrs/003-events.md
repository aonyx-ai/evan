# ADR-003: Events

## Status

Accepted

## Context

An event records something that happened, such as the opening of an account.
An event in the [append-only log][adr-002] can outlive the Rust type that
the application used to create it.

During a deployment, an older version of the application might read an
event that a newer version wrote. A tool that inspects the log might know
none of the application's types. Both should be able to tell what kind of
event they have read without decoding its details.

The [first version of `Event`][#6] separated the kind from the details.
As Evan grew, we found other information that readers needed regardless
of the kind. An [id][#16] lets a reader refer to a particular event. A
[timestamp][#53] lets it show when something happened.

Applications also need to attach metadata to events. For example, an audit
report might need to show who requested a change. Before Evan [added a
field for metadata][#54], an application put that information in each
payload. The report then had to understand each payload format to answer
the same question.

## Decision

**Evan uses the same `Event` type for appends and reads, independent of
the application's Rust types.** The application decides what its events
mean and how to encode their contents.

This ADR defines five fields of an event:

- The **id** identifies one event in the log. The builder generates a
  random UUID unless the application supplies an id.
- The **kind** is a name the application chooses for what happened, such
  as `account.opened`. Evan keeps no list of known kinds and does not
  derive a kind from a Rust type.
- The **payload** holds the details of the event, such as the name of the
  account owner.
- The **metadata** describes the event itself, such as who requested the
  change.
- The **time of recording** (`recorded_at`) defaults to the time at which
  the application builds the event. The application can supply another
  time, such as when the event occurred in an external system.

A store records the id and the time that the event carries. It does not
replace them with values of its own.

Evan stores the payload and metadata separately and returns the exact
bytes the application supplied for each. It does not decode them, require
valid UTF-8, or check that the payload matches the kind. Metadata defaults
to an empty sequence of bytes, so readers do not need a separate case for
missing metadata.

Evan uses separate fields for values it needs, so it never has to decode
the payload or metadata. For example, it compares kinds as text.

An event also has tags. How tags select events and how the log handles a
second append with the same id are separate decisions.

## Alternatives

### Return Application Types From the Log

A `Log<AccountEvent>` could decode each event for the reader. If that were
the only way to read the log, an inspection tool would need the application's
`AccountEvent` type. An older reader would also need a way to represent a
variant that a newer version added. With `Event`, a reader can inspect the
kind before it decides whether to decode the payload.

### Require JSON

A common format would let tools inspect the contents of events without the
application's code. But requiring JSON would rule out other encodings, such
as Protocol Buffers. Applications can already choose JSON independently.

[Issue #51][#51] left a change to PostgreSQL `jsonb` for a later decision.
Storing only `jsonb` would lose the original whitespace and the order of
object keys. Evan could no longer guarantee that a read returns the exact
bytes the application supplied.

### Define Metadata Fields in Evan

A field such as `requested_by` would give every reader a common name for
the requester. But Evan would have to define how to identify a requester,
even though no operation on the log needs that information. The application
can instead define its own metadata format once for all its events.

### Let the Database Assign the Id

If the database assigned the id on insert, the application might lose its
connection after the insert succeeded but before it received the id. It
would then have no id to reuse on a second attempt.

### Let the Store Set the Time

In [Evan 0.4.0][#53], the store set the time on append. Reads returned a
`RecordedEvent` that wrapped the original `Event` and added the time.
Only the store knew when it recorded the event, and the separate type
prevented the application from setting that time.

The wrapper added work to every read. Callers had to unwrap the event and
handle a missing time for events recorded before 0.4.0. In [Evan 0.5.0][#59],
we removed the wrapper and made `recorded_at` a field of `Event` that always
has a value. Appends and reads now use the same type, so an event carries
its time before the append. The time therefore comes from the application
and not from the store.

## Consequences

- A tool can list kinds and copy events without decoding a payload. An
  audit report that knows the metadata format can show who requested a
  change even for a kind it has never seen.
- A tool needs to know the encoding to interpret the details. For example,
  PostgreSQL stores the payload as bytes, so inspecting a JSON field in
  SQL requires decoding those bytes first.
- An application can rename a Rust type and keep the same kind. If it
  changes the kind for new events, readers that need the full history must
  recognize both names.
- A successful append does not guarantee that a reader can decode the
  payload. The application is responsible for validation and for handling
  older formats.
- An Evan query cannot select events by a value inside the payload or
  metadata.
- To retry an append, the application can reuse the event. If it builds
  the event again, it must supply the original id to preserve its identity.
- `recorded_at` need not match the time of the append. Readers cannot
  infer the order of events from their timestamps.
- The builder drops fractions of a microsecond to match the precision of
  PostgreSQL. This keeps the timestamp the same on a round trip.

[#6]: https://github.com/aonyx-ai/evan/pull/6
[#16]: https://github.com/aonyx-ai/evan/pull/16
[#51]: https://github.com/aonyx-ai/evan/issues/51
[#53]: https://github.com/aonyx-ai/evan/pull/53
[#54]: https://github.com/aonyx-ai/evan/pull/54
[#59]: https://github.com/aonyx-ai/evan/pull/59
[adr-002]: 002-append-only-event-log.md
