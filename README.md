# Evan

[![Crates.io][crates-badge]][crates]
[![Documentation][docs-badge]][docs]
[![License][license-badge]][license]

Evan is an **embeddable event log for Rust**. Your application records a
fact, such as `account.opened`, as an event. Different parts of the
application then read these events in the order of recording. For example, a
billing job and an audit report each keep their own place in the same log.

You can keep the log in memory, or in PostgreSQL together with the tables of
your application. Evan is a library and not a server, so you have nothing
new to deploy. You decide when to read the log, what each event means, and
how to encode its payload.

**Status:** Evan is in early development. Its API and its PostgreSQL schema
can change. Before you upgrade a database whose events you must keep, read
the [guidance for the schema][schema].

## Try It Without a Database

You need Rust 1.94 or later. Create a small application, and add Evan and
[Tokio] to it:

```sh
cargo new evan-demo
cd evan-demo
cargo add evan
cargo add tokio@1 --features macros,rt
```

Put this code in `src/main.rs`:

```rust
use evan::memory::Store;
use evan::{Event, Log};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let log = Log::new(Store::new());
    let event = Event::builder()
        .kind("account.opened")
        .payload(br#"{"owner":"Ada"}"#)
        .build();
    log.append(event).await?;

    let mut audit = log.subscribe("audit");
    while let Some(recorded) = audit.next().await? {
        println!("{}", recorded.event().kind());
        audit.acknowledge().await?;
    }
    Ok(())
}
```

Run `cargo run`. The program prints `account.opened` and stops, because
`next` returns `None` when the reader has read each event of the log. The
events in memory are lost when the program stops. For a reader that
continues after a restart, use the [PostgreSQL store].

## When to Use Evan

- **Build a table from events.** A projection is a reader that builds a view
  from events, such as a table of open accounts. In PostgreSQL, you can save
  the rows of the projection and its new place in one transaction. If the
  transaction rolls back, the reader gets the same event again.
- **Make a decision about a part of the log.** Give your events tags, such
  as `account:123`. Read the events with the kinds and the tags that a
  decision depends on, and append the result through this selection. If the
  log recorded one more of these events after the read, Evan tells you to
  decide again. This pattern is a [Dynamic Consistency Boundary][dcb]. You
  do not divide the log into streams before you know your model.
- **Keep a row and its event together.** For example, your application
  changes a row and records `identity.linked`. Append the event on the
  connection that changed the row. PostgreSQL then commits the two together,
  or not at all. Each append takes one lock, so that each reader gets the
  events in one order. Thus keep the transaction of an append short.

## Where to Go Next

| Guide              | What It Tells                                                              |
| ------------------ | -------------------------------------------------------------------------- |
| [Core crate]       | Events, subscriptions with a name, guarded decisions, and the memory store |
| [PostgreSQL store] | The schema, the store, and the functions for your own transactions         |
| [Laravel store]    | The same log on the connections and transactions of Laravel for Rust       |

The API reference of each crate is on docs.rs: [`evan`][docs],
[`evan-postgres`][docs-postgres], and [`evan-laravel`][docs-laravel].

## Contributing

We welcome questions, bug reports, and examples of how you use Evan. Open an
[issue][issues] for each of them. For a change to the code, install the
pinned tools with [mise], and run the checks:

```sh
mise install
mise run rakko -- pre-commit
mise run rakko -- test-rust-docs
```

The command `mise run rakko -- test-rust` needs a PostgreSQL server. Set
`DATABASE_URL` to a user that can create databases, because each test
creates a database of its own. [AGENTS.md][agents] has the conventions of
the project, and [adrs] has the records of its design decisions.

## License

Copyright (c) 2026 Aonyx B.V. Licensed under either the
[Apache License, Version 2.0][apache] or the [MIT license][mit], at your
option.

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

[adrs]: adrs
[agents]: AGENTS.md
[apache]: LICENSE-APACHE
[core crate]: crates/evan/README.md
[crates]: https://crates.io/crates/evan
[crates-badge]: https://img.shields.io/crates/v/evan.svg
[dcb]: https://dcb.events
[docs]: https://docs.rs/evan
[docs-badge]: https://docs.rs/evan/badge.svg
[docs-laravel]: https://docs.rs/evan-laravel
[docs-postgres]: https://docs.rs/evan-postgres
[issues]: https://github.com/aonyx-ai/evan/issues
[license]: #license
[laravel store]: crates/evan-laravel/README.md
[license-badge]: https://img.shields.io/crates/l/evan.svg
[mise]: https://mise.jdx.dev
[mit]: LICENSE-MIT
[postgresql store]: crates/evan-postgres/README.md
[schema]: crates/evan-postgres/README.md#create-the-tables
[tokio]: https://tokio.rs
