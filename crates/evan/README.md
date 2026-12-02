# Evan

Evan is the start of an embeddable event log for Rust applications. It
defines the event that the log will record, and it does not depend on the
types of an application.

An `Event` carries a kind and an encoded payload. The application chooses a
kind that stays stable when it renames its Rust types, and it chooses how to
encode the payload. Evan keeps both exactly as it receives them, so a reader
that does not know the types of the application can still carry an event and
show its kind.

## Usage

```rust
use evan::Event;

let event = Event::builder()
    .kind("account.opened")
    .payload(br#"{"owner":"Ada"}"#)
    .build();

assert_eq!(event.kind().get(), "account.opened");
```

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
