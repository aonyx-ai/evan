<!-- markdownlint-disable-file MD013 MD024 -->

# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog], and this project adheres to
[Semantic Versioning].

## [0.5.0] - 2026-12-09

### Changed

- evan-postgres writes the time of each event and requires a time in each row of `evan_events`, so give each old event a time before you upgrade, then call `migrate` or run the statements in the README ([#59])
- `Event::recorded_at` returns the time of the event, in whole microseconds, which the builder sets to the current time and which the application can set with `recorded_at` of the builder, and the getter is no longer deprecated ([#59])

### Removed

- `RecordedEvent` is gone, and each read returns an `Event` again, also in the `Store` and `Reader` traits and in evan-postgres ([#59])

## [0.4.0] - 2026-12-09

### Added

- `RecordedEvent` holds an event that the log returns, and its getter `recorded_at` gives the time at which the store recorded the event, deprecated from its first release because a later release makes the time mandatory and changes its type ([#53])
- `Metadata` holds data about an event itself as bytes that Evan does not read, and `Event::metadata` returns it, empty unless the builder of the event sets it ([#54])

### Changed

- evan-postgres keeps the time of recording in the new column `recorded_at` of `evan_events`, which `migrate` adds, and which an application that created its tables with `create_tables` adds with the statements in the README before it upgrades ([#53])
- Each read returns a `RecordedEvent` in place of an `Event`, also in the `Store` and `Reader` traits and in evan-postgres, so use `RecordedEvent::event` or `into_event` to get the event that the application appended ([#53])
- evan-postgres keeps the metadata in the new column `metadata` of `evan_events`, which `migrate` adds, and which an application that created its tables with `create_tables` adds with the statements in the README before it upgrades ([#54])

## [0.3.0] - 2026-12-07

### Added

- `Log::find` returns the event with an id, or `None` if the log holds no such event ([#47])
- `find_on_connection` of evan-postgres reads the event with an id on a connection of the application ([#47])

### Changed

- The `Store` trait requires the new function `find`, so an implementation of the trait must add it ([#47])

## [0.2.0] - 2026-12-07

### Added

- `select_in_transaction` of evan-postgres reads the events of a decision and guards its append in a transaction of the application ([#43])

### Changed

- A `Query` selects events by several rules: build it with `Query::any_of` from one `QueryItem` for each rule, in place of `Query::builder`, and read its rules with `Query::items`, in place of `Query::kinds` and `Query::tags` ([#42])

## [0.1.0] - 2026-12-05

### Added

- Record events and read them in the order of recording, in memory with `evan` or in PostgreSQL with `evan-postgres` ([#37])

[keep a changelog]: https://keepachangelog.com/en/1.1.0/
[semantic versioning]: https://semver.org/spec/v2.0.0.html
[0.1.0]: https://github.com/aonyx-ai/evan/releases/tag/evan@0.1.0
[#37]: https://github.com/aonyx-ai/evan/pull/37
[0.2.0]: https://github.com/aonyx-ai/evan/releases/tag/evan@0.2.0
[#43]: https://github.com/aonyx-ai/evan/pull/43
[#42]: https://github.com/aonyx-ai/evan/pull/42
[0.3.0]: https://github.com/aonyx-ai/evan/releases/tag/evan@0.3.0
[#47]: https://github.com/aonyx-ai/evan/pull/47
[0.4.0]: https://github.com/aonyx-ai/evan/releases/tag/evan@0.4.0
[#53]: https://github.com/aonyx-ai/evan/pull/53
[#54]: https://github.com/aonyx-ai/evan/pull/54
[0.5.0]: https://github.com/aonyx-ai/evan/releases/tag/evan@0.5.0
[#59]: https://github.com/aonyx-ai/evan/pull/59
