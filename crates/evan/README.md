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

## Errors

`append`, `next`, and `acknowledge` return an error when the store fails. The
store in memory never fails, but the functions return a `Result` with each
store. Thus the
code of the application does not change when it changes the store.

An error has two variants. `StoreUnavailable` means that the store cannot be
reached now, so a later call can succeed. `StoreFailed` is each other fault.
The source of the error gives the details of the store.

An error of `append` does not prove that the log did not record the event. A
store can record the event and then lose the connection before it confirms
the append. To make sure that the log contains the event, keep a clone and
append it again. The log does not record the same event two times.

## Stores

A store is a type that implements the `Store` trait, and its `Reader` returns
the events to a subscription. A crate implements the two traits to keep events
in a new place. The documentation of each trait gives the rules that a store
must keep.

The two traits use the `async_trait` macro of the `async-trait` crate. Thus a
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
