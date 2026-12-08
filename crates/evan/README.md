# Evan

[![Crates.io][crates-badge]][crates]
[![Documentation][docs-badge]][docs]

The `evan` crate records events and returns them in the order of recording.
Your application uses a [`Log`], and the store of the log decides where the
events are kept. Use [`memory::Store`] for tests and experiments. Use
[evan-postgres] when the events and the places of the readers must stay
after a restart.

Add the crate with `cargo add evan`. It needs no database, and it brings no
asynchronous runtime, so it works with the executor of your application. The
[quick start of the repository][quick-start] runs a first example with Tokio.

## Append an Event and Continue a Reader

```rust
use evan::memory::Store;
use evan::{Event, Log, RecordedEvent, Tag};

async fn audit() -> Result<(), Box<dyn std::error::Error>> {
    let log = Log::new(Store::new());
    let opened = Event::builder()
        .kind("account.opened")
        .tags([Tag::new("account:123")])
        .payload(br#"{"owner":"Ada"}"#)
        .build();
    log.append(opened.clone()).await?;

    let mut reader = log.subscribe("audit");
    let recorded = reader.next().await?;
    assert_eq!(recorded.map(RecordedEvent::into_event), Some(opened));
    reader.acknowledge().await?;
    drop(reader);

    let mut resumed = log.subscribe("audit");
    assert_eq!(resumed.next().await?, None);
    Ok(())
}
```

`next` returns a `RecordedEvent`. It holds the event that you appended, and
the time at which the store recorded it. `event` gives a reference to your
event, and `into_event` gives the event itself.

`next` moves this reader forward. `acknowledge` saves the place of the
reader under its name, after **all** events that `next` returned. Call it
after you handled the events. If you handle an event and the acknowledgment
then fails, a new reader with the same name gets that event again. Thus
accept an event a second time.

`None` tells that the reader has read each event that the log holds now. It
does not tell that the log is closed, so call `next` again after a later
append.

Give each independent reader a name of its own. Do not use two subscriptions
of a log with the same name at the same time, because the last
acknowledgment replaces the other. For workers that share a name, the
PostgreSQL store has the `TransactionalSubscription`.

## Choose the Parts of an Event

- **Kind:** a name that stays the same, such as `account.opened`. You can
  then rename your Rust types, and the events in the log keep their kind.
- **Payload:** bytes in an encoding that you choose. Evan does not decode
  or check them.
- **Metadata:** optional bytes for data about the event itself, such as
  who asked for the change. You choose the encoding, and Evan does not
  decode or check them. An event without metadata has empty metadata.
- **Tags:** optional identifiers, such as `account:123` or `region:west`.
  You can select events by their tags, and Evan does not read a payload for
  that.
- **Id:** a UUID that the builder creates. A log records an event with a
  given id only one time. Thus keep the event or its id for a second
  attempt. An append of a clone is safe. A new event with the same payload
  gets a different id. A second append with the same id does not change the
  first event. `Log::find` returns the event with an id, so a part of your
  application can keep only the id and read the event later.

## Guard a Decision

Two requests can try to register the same username at the same time. Each
one can read that the name is free. `Log::append` does not check what a
request read. Thus select the registration events of that name, and append
through the [`Selection`] that you get.

```rust
use evan::{AppendOutcome, Event, EventId, Kind, Log, Query, QueryItem, Tag};

async fn register(
    log: &Log,
    username: &str,
    request_id: EventId,
) -> Result<bool, Box<dyn std::error::Error>> {
    let tag = Tag::new(format!("username:{username}"));
    let query = Query::any_of([QueryItem::builder()
        .kinds([Kind::new("user.registered")])
        .tags([tag.clone()])
        .build()]);
    let claim = Event::builder()
        .id(request_id)
        .kind("user.registered")
        .tags([tag])
        .payload(b"{}")
        .build();

    loop {
        let selection = log.select(&query).await?;
        if let Some(owner) = selection.events().first() {
            return Ok(owner.event().id() == request_id);
        }
        match selection.append(claim.clone()).await? {
            AppendOutcome::Recorded => return Ok(true),
            AppendOutcome::SelectionOutdated => continue,
        }
    }
}
```

A query has one item for each rule of the decision. An item selects an
event that has **one of its kinds and each of its tags**. An item without
kinds selects no event, and an item without tags selects the events of its
kinds with any tags. `select` loads each selected event into memory, so give
the query only what the decision needs.

In the example, the query selects the new claim itself. Thus when the log
records the claim of one request, the selection of the other request is
outdated. An event for a different username does not make it outdated.

The rule holds only if each writer that claims a name uses the guard. The
example treats a registration as permanent. If a user can release a name,
add the kind of the release event to the query, and decide with all selected
events.

If the store loses its connection during an append, the log can hold the
event already. After such an error, append through the same selection again,
or call `register` again with the same id. `Recorded` tells that the log
holds an event with that id. It does not tell that this attempt recorded it.

### Guard More Than One Rule

Some decisions depend on two rules. For example, a booking needs a seat that
is free and a passenger who has no seat. Give the query one item for each
rule. The query then selects an event that **one of its items** selects.

```rust
use evan::{Kind, Query, QueryItem, Tag};

fn bookings(tag: String) -> QueryItem {
    QueryItem::builder()
        .kinds([Kind::new("seat.booked"), Kind::new("seat.released")])
        .tags([Tag::new(tag)])
        .build()
}

let query = Query::any_of([
    bookings("seat:12A".to_owned()),
    bookings("passenger:ada".to_owned()),
]);
```

Give the booking the tags `seat:12A` and `passenger:ada`, so that each item
selects it. Then the selection is outdated after a different booking of the
seat, and also after a different booking for the passenger. The log records
only one of two such bookings that are made at the same time.

## Implement a Store

Most applications use only `Log`, [`Subscription`], and `Selection`. To keep
the events in a new place, implement three traits. [`Store`] appends, finds,
and selects events. [`Reader`] reads events and saves a place. [`Guard`]
checks a selection and appends in one atomic step. The documentation of each
trait gives its rules for the order, for a second attempt, and for errors.
The traits use the `async_trait` macro, so an implementation uses it too.

## License

Copyright (c) 2026 Aonyx B.V. Licensed under either the [Apache License,
Version 2.0][apache] or the [MIT license][mit], at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

[`guard`]: https://docs.rs/evan/latest/evan/trait.Guard.html
[`log`]: https://docs.rs/evan/latest/evan/struct.Log.html
[`memory::store`]: https://docs.rs/evan/latest/evan/memory/struct.Store.html
[`reader`]: https://docs.rs/evan/latest/evan/trait.Reader.html
[`selection`]: https://docs.rs/evan/latest/evan/struct.Selection.html
[`store`]: https://docs.rs/evan/latest/evan/trait.Store.html
[`subscription`]: https://docs.rs/evan/latest/evan/struct.Subscription.html
[apache]: https://www.apache.org/licenses/LICENSE-2.0
[crates]: https://crates.io/crates/evan
[crates-badge]: https://img.shields.io/crates/v/evan.svg
[docs]: https://docs.rs/evan
[docs-badge]: https://docs.rs/evan/badge.svg
[evan-postgres]: https://crates.io/crates/evan-postgres
[mit]: https://opensource.org/licenses/MIT
[quick-start]: https://github.com/aonyx-ai/evan#try-it-without-a-database
