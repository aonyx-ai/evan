# Evan

Evan is the start of an embeddable event log for Rust applications. It
records events, returns them in the order of recording, and does not depend
on the types of an application.

An `Event` carries a kind and an encoded payload. The application chooses a
kind that stays stable when it renames its Rust types, and it chooses how to
encode the payload. Evan keeps both exactly as it receives them, so a reader
that does not know the types of the application can still carry an event and
show its kind.

An event can also have tags. A tag is a text that tells what the event is
about, such as `account:123`. A reader can use tags to select the events of
one thing, and Evan does not interpret them.

Each event also has an id, which is a random UUID that the builder creates.
The id identifies the event in each process, for example in a message of a
logger. A log records an event with a given id only one time.

The application appends events to a `Log`. A `Subscription` returns these
events in the order of recording. When a subscription has returned all events,
`next` returns `None`. If the log records more events after that, a later call
to `next` returns them. The functions are asynchronous, so they work with any
executor of futures.

A subscription has a name, and the log keeps one place for each name. After
the application has handled the events, it calls `acknowledge`, and the log
saves the place. A later subscription with the same name continues after the
acknowledged events. If the process stops before the acknowledgment, the next
subscription returns the same events again. Thus the application gets each
event one time or more, and it must accept an event that it has handled
before. A subscription with a new name starts at the beginning of the log.

An application can also guard a decision with the log. A `Query` is a list
of kinds and a list of tags, and `select` returns the events that the query
selects as a `Selection`. The application decides with these events, and it
appends the result through the selection. The log records that event only if
it recorded no other selected event after the selection. Thus if two tasks
decide at the same time and each result is an event that the query selects,
the log records only one result.

A log keeps its events in a store, and the application chooses the store when
it creates the log. The `memory` module holds a store that keeps its events in
the memory of the process. It is for tests, for prototypes, and for
applications that do not need their events after the process stops. The
`evan-postgres` crate holds a store that keeps its events in a PostgreSQL
database. All other code uses the `Log` in the same way with each store.

## Usage

```rust
use evan::memory::Store;
use evan::{Event, Log};

async fn record_and_read() -> Result<(), Box<dyn std::error::Error>> {
    let log = Log::new(Store::new());

    let event = Event::builder()
        .kind("account.opened")
        .payload(br#"{"owner":"Ada"}"#)
        .build();
    log.append(event).await?;

    let mut subscription = log.subscribe("accounts");
    while let Some(event) = subscription.next().await? {
        assert_eq!(event.kind().get(), "account.opened");
        subscription.acknowledge().await?;
    }

    Ok(())
}
```

## Decisions

Some rules need all events about one thing, such as "a user name is taken
only one time". A subscription cannot enforce such a rule, because it can be
behind the log. A selection can, because the log checks it in the append.

Do these steps for such a decision:

1. Build a `Query` with the kinds that can change the decision and the tags
   of the thing.
2. Call `select` on the log to read the events that the query selects.
3. Decide with the events of the selection.
4. Call `append` on the selection with the new event. Give the event the tags
   of the query, so that it makes other selections outdated.
5. If `append` returns `SelectionOutdated`, start again at step 2.

```rust
use evan::{AppendOutcome, Event, EventId, Kind, Log, Query, Tag};

async fn register(
    log: &Log,
    username: &str,
    id: EventId,
) -> Result<bool, Box<dyn std::error::Error>> {
    let tag = Tag::new(format!("username:{username}"));
    let query = Query::builder()
        .kinds([Kind::new("user.registered")])
        .tags([tag.clone()])
        .build();
    let registered = Event::builder()
        .id(id)
        .kind("user.registered")
        .tags([tag])
        .payload(b"{}")
        .build();

    loop {
        let selection = log.select(&query).await?;
        if let Some(first) = selection.events().first() {
            return Ok(first.id() == id);
        }

        match selection.append(registered.clone()).await? {
            AppendOutcome::Recorded => return Ok(true),
            AppendOutcome::SelectionOutdated => {}
        }
    }
}
```

`SelectionOutdated` is not an error. It tells that the log recorded a
selected event after the selection, so the application decided without that
event. An event that the query does not select does not make the selection
outdated.

`select` reads all selected events into memory. Thus give the query the tags
that keep the selection small.

### After an Error

An error of `append` does not prove that the log did not record the event.
The application has two ways to make sure:

- Append a clone of the event again through the same selection. The log
  records an event with a given id only one time.
- Keep the id of the event, and decide again later with the same id. In the
  example, the caller keeps the id with its request and calls `register`
  again. The function then finds its own event in the new selection.

Do not decide again with a new id. The new selection can contain the event of
the first call, and the function then reports that a different user has the
name. Do not use a plain `append` of the log for the second append, because
it makes no check.

`Recorded` tells that the log contains an event with this id. It does not
tell that this call recorded it. Thus do not use `Recorded` as the signal to
do an effect outside the log one time only.

### Limits of the Guard

The log checks only the events that the query selects. Thus the rule holds
only if each event that can change the decision has a kind and the tags of
the query. If two tasks append events that the query does not select, the log
records both.

Only an append through a selection makes the check. A plain `append` of the
log always records its event. Thus each part of the application that records
such an event must append through a selection.

## Errors

`append`, `select`, `next`, and `acknowledge` return an error when the store
fails. The store in memory never fails, but the functions return a `Result`
with each store. Thus the code of the application does not change when it
changes the store.

An error has two variants. `StoreUnavailable` means that the store cannot be
reached now, so a later call can succeed. `StoreFailed` is each other fault.
The source of the error gives the details of the store.

An error of `append` does not prove that the log did not record the event. A
store can record the event and then lose the connection before it confirms
the append. To make sure that the log contains the event, keep a clone and
append it again. The log does not record the same event two times. This is
also true for an append through a selection. Use the same selection for the
second append, because a new selection can contain the event.

## Stores

A store is a type that implements the `Store` trait. Its `Reader` returns the
events to a subscription, and its `Guard` records the event of a selection. A
crate implements the three traits to keep events in a new place. The
documentation of each trait gives the rules that a store must keep.

The three traits use the `async_trait` macro of the `async-trait` crate. Thus a
crate that implements them also depends on `async-trait`, and it puts the
macro on each `impl` block.

## License

Copyright (c) 2026 Aonyx B.V.

Licensed under either of

- Apache License, Version 2.0 (<http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license (<http://opensource.org/licenses/MIT>)

at your option.

## Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
