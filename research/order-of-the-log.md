# The Order of the Log With Many Writers

This research answers issue #75 of the map in issue #74. The question is how
other event stores on PostgreSQL keep the order of a log when many writers
append at the same time, and which of them do it without one lock for each
append. The research then compares each answer with the contract of `evan`.

The research read the source code of each store at one commit. Each claim
links to the file and the lines at that commit. The research ran no code.

## The Problem

PostgreSQL gives a sequence value to a row when the row is inserted, not when
the transaction commits. A call to `nextval` is never rolled back
([PostgreSQL: sequence functions][pg-sequence]). Thus:

- Transaction A gets position 5. Transaction B gets position 6.
- B commits first. A reader reads position 6 and saves it as its place.
- A commits. Position 5 is now visible, but the reader is after it. The reader
  never returns event 5.

`evan-postgres` prevents this with one advisory lock. Each append takes the
lock in its transaction, and PostgreSQL holds the lock until the transaction
ends ([`lock.rs`][evan-lock]). Thus the next append gets its position only
after the previous append committed. `append_in_transaction` takes the same
lock in the transaction of the application, so the application decides how
long other appends wait ([`transactional_append`][evan-append]).

## Terms

- **Position**: the number that a sequence gives to an event. A reader saves
  the position of the last event that it handled.
- **Gap**: a position with no visible event, while a higher position is
  visible. A gap has two causes. A transaction that is still open holds the
  position (the gap fills later), or a transaction rolled back (the gap never
  fills). A reader cannot see which cause applies from the table alone.
- **In flight**: a transaction that has a position and has not committed or
  rolled back.
- **Watermark**: a position below which no transaction is in flight. A reader
  that reads only up to the watermark cannot skip an event.
- **High-water mark**: the name that Marten uses for its watermark.
- **xid**: the transaction id of PostgreSQL. A transaction gets an xid at its
  first write. `xid8` is the 64-bit form.
- **xmin**: the lowest xid that is still active in a snapshot.
  `pg_snapshot_xmin(pg_current_snapshot())` returns it
  ([PostgreSQL: snapshot functions][pg-snapshot]). The xids come from one
  counter for the whole server, so xmin also counts transactions in other
  databases of the same server.
- **Contract of evan**: one order of recording that each reader sees, a reader
  that continues from a saved position, and an append inside a transaction of
  the application ([`Log`][evan-log], [`Subscription`][evan-subscription]).

## Comparison

| Store                   | How a writer gets its position                                                 | What the reader does to skip no event                                                  | What writers wait for                    | Cost                                                                                    | Fits the contract of evan                           |
| ----------------------- | ------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------- | ---------------------------------------- | --------------------------------------------------------------------------------------- | --------------------------------------------------- |
| evan-postgres today     | Identity column, under one advisory lock                                       | Nothing extra; the lock makes commit order equal position order                        | One global advisory lock until commit    | One append at a time; an application transaction holds the lock                         | Yes (the baseline)                                  |
| Python `eventsourcing`  | `bigserial`, under `LOCK TABLE ... IN EXCLUSIVE MODE`                          | Nothing extra; the table lock                                                          | One table lock until commit              | One append at a time                                                                    | Yes, same design as evan                            |
| Rails Event Store       | Sequence; opt-in global advisory lock                                          | Linearized repository: the lock; default repository: nothing                           | Opt-in global advisory lock              | One append at a time; the default can skip                                              | Linearized: yes; default: no                        |
| Commanded EventStore    | Counter row `stream_id = 0`, updated by each append                            | Nothing extra; the row lock gives gapless positions in commit order                    | Row lock on the counter row until commit | One append at a time                                                                    | Yes, but it is a global lock                        |
| Message DB              | `bigserial`, under an advisory lock per category                               | Nothing extra; a reader reads one category, and the lock covers that category          | Advisory lock per category               | No order across categories; no reader of all messages                                   | Only as a global lock, because evan has one log     |
| SQLStreamStore          | Sequence                                                                       | At the end of the log, reads again once after 3 s if it sees a gap                     | Row lock per stream                      | 3 s delay; a gap open longer than 3 s is skipped                                        | No: can skip an event                               |
| Akka Persistence JDBC   | Sequence                                                                       | Waits for a missing position for 10 tries of 1 s, then treats it as missing            | Nothing global                           | 10 s delay; loss after 10 s                                                             | No: can skip an event                               |
| Axon Framework          | Sequence                                                                       | The token keeps the set of gaps and returns late events out of order                   | Nothing global                           | Readers see different orders; a gap is dropped after 60 s                               | No: no single order                                 |
| Eventuous               | Identity column                                                                | Holds at a gap; can insert a tombstone at the gap; abandons a gap after 1 h by default | Row lock per stream                      | The reader writes; a long transaction stalls it; 1 h abandon                            | Tombstone part: yes; defaults: no                   |
| Marten (9.23 and later) | `nextval` on a sequence                                                        | High-water mark; skips a gap only when no live transaction can fill it                 | Row lock per stream                      | Background agent; complex probe; a long transaction stalls readers                      | Yes in the default mode; no in the time-only mode   |
| Disintegrate            | Sequence; the writer first records the sequence value as shared advisory locks | Reads only up to the lowest recorded value of a writer in flight                       | Nothing                                  | `pg_locks` scan for each read; a long append stalls readers                             | Yes; closest to the leaning of #74                  |
| Emmett (and Watermill)  | Sequence plus the `xid8` of the transaction                                    | Reads only rows with an xid below xmin, in the order (xid, position)                   | Nothing                                  | Any long writing transaction on the server stalls readers; the saved position is a pair | Yes, with these costs                               |
| PgQ                     | Sequence plus the xid; a ticker records snapshots                              | Reads a batch: rows visible in snapshot N and not in snapshot N-1                      | Nothing                                  | Ticker process; delay of one tick; the order is (tick, position)                        | Yes; a long transaction does not stall other events |

## The Answers by Family

The stores give five different answers.

1. **One lock for all appends.** evan, Python `eventsourcing`, the linearized
   repository of Rails Event Store, and Commanded EventStore. The lock makes
   commit order equal position order. Message DB uses the same idea with a
   smaller scope: one lock for each category, which is also the scope of its
   only cross-stream reader.
2. **A timeout on a gap.** SQLStreamStore, Akka Persistence JDBC, Axon, the
   defaults of Eventuous, and Marten before 9.23. The reader waits for a fixed
   time, then moves past the gap. An event in a transaction that is open longer
   than the timeout is lost for that reader.
3. **A watermark from the positions in flight.** Marten 9.23 and later, and
   Disintegrate. The reader finds the lowest position that a live transaction
   can still fill, and stops below it. The order of the log stays the order of
   the positions.
4. **A watermark from transaction ids.** Emmett and Watermill. Each row keeps
   the xid of its transaction. The reader reads only rows with an xid below
   xmin. The order of the log becomes the order of the xids.
5. **Batches between snapshots.** PgQ. A background ticker saves snapshots. A
   batch holds the rows that became visible between two snapshots. The order
   of the log becomes the order of commit, in steps of one tick.

Eventuous adds a sixth technique to a timeout: the reader fills the gap itself
with a tombstone row, and the unique index makes that insert wait for the
writer that holds the position.

## Fit With the Contract of Evan

The standing rule of #74 says that a design that can make a reader skip an
event is not a candidate. Thus family 2 is out. With `append_in_transaction`,
a transaction that stays open for longer than a timeout is a normal case, not
an error. For example, an application opens a transaction, appends an event,
and then calls a slow service for 5 s before it commits. SQLStreamStore moves
past that event after 3 s, and the event is lost for that reader.

Axon is also out, because its readers do not see one order. Reader 1 reads
event 6, then the late event 5. Reader 2 starts later and reads 5, then 6.

Family 1 fits, and it is what evan has today. A smaller scope of the lock, as
in Message DB, gives no gain for evan, because evan has one log and one reader
of all events.

Families 3, 4, and 5 fit. None of them makes a writer wait for another
writer. Each one has a different cost when the application keeps a
transaction open:

| Design                 | A long transaction of the application stalls readers from                     | Who is stalled                                              | Saved position         |
| ---------------------- | ----------------------------------------------------------------------------- | ----------------------------------------------------------- | ---------------------- |
| Marten high-water mark | The `nextval` of the append until commit                                      | Each reader, at the first gap                               | One number             |
| Disintegrate epoch     | The start of the append until commit                                          | Each reader, at the lowest position in flight               | One number             |
| Emmett xmin            | The first write of the transaction (when it gets an xid) until commit         | Each reader, for each transaction on the server that writes | A pair (xid, position) |
| PgQ batches            | Nothing: the events of that transaction come in the batch in which it commits | Nobody                                                      | A tick id              |
| Eventuous tombstone    | The start of the append until commit, after the gap timeout                   | The reader, which waits inside its insert                   | One number             |

The stall is the price of the standing rule. A watermark design does not lose
an event, but it cannot return an event that is after a transaction in flight.
For example, transaction A appends at position 5 and stays open for 30 s.
Transactions B to Z append and commit positions 6 to 30. Each reader stops at
position 4 for 30 s.

Emmett has a wider stall than the others. xmin counts every transaction on
the server that has an xid, also in an unrelated database. A migration that
runs for 10 minutes in another database stops each reader for 10 minutes.

## Forks for the Prototype of the Reader

The later ticket asks: "Can a reader stay correct when appends commit out of
the order of their positions?" The research leaves these forks:

1. **The source of the watermark.** A record of the positions in flight
   (Disintegrate uses shared advisory locks and reads `pg_locks`; Marten
   probes `pg_locks`, `pg_stat_activity`, and the snapshot), xmin (Emmett), or
   snapshots of commit (PgQ).
2. **The type of the saved position.** Disintegrate and Marten keep one
   number. Emmett saves a pair, and PgQ saves a tick. A pair or a tick changes
   the column `evan_subscriptions.position` and the order that a reader sees.
3. **The snapshot of the watermark.** The watermark must come from a snapshot
   that is not later than the snapshot of the read. Marten states this rule in
   [`GapDetector.cs`][marten-gapdetector]. In Disintegrate, the epoch function
   runs its own statements inside the read statement. Under `READ COMMITTED`,
   those statements can take later snapshots than the read. A writer that
   commits in between can then be below the epoch but not in the read. This is
   a possible fault that the research found by reading the code. The research
   did not reproduce it.
4. **The registration order.** A writer must record its lowest possible
   position before it draws a value from the sequence. Disintegrate records
   the current value of the sequence, then draws a higher one.
5. **The policy for a stall.** The standing rule forbids a skip. Marten gives
   an opt-in cap that skips after a time, and it recommends
   `idle_in_transaction_session_timeout` instead.

## Forks for the Condition of an Append

Today the global lock also guards the condition of
`append_in_transaction_unless_selected`. The append checks the query and
inserts under the lock, so no other append can record a selected event between
the check and the commit. If the lock goes, the condition needs a different
guard. Issue #76 researches this. The stores show three options:

- **`SERIALIZABLE` for each append.** Disintegrate runs each append at
  `SERIALIZABLE` and lets PostgreSQL find the conflict
  ([`event_store.rs`][disintegrate-append]). This works only if every writer
  that can add a selected event is also `SERIALIZABLE`. evan now requires
  `READ COMMITTED` for a conditional append.
- **A lock for each key.** Marten, Message DB, SQLStreamStore, and Eventuous
  lock one stream or one category. For evan, the key can be a tag of the
  query. An unconditional append must then take the same lock for each of its
  tags.
- **Keep the global lock only for conditional appends.** This is not
  sufficient alone. An unconditional append that does not take the lock can
  still add a selected event between the check and the commit.

## Stores

### Marten

Marten is a .NET document database and event store on PostgreSQL. The
research read commit [`c44cf54`][marten-repo].

**Position.** Each event gets `seq_id` from `nextval` on `mt_events_sequence`.
Appends to the same stream wait for a row lock on `mt_streams`
([`docs/events/appending.md`, lines 286 to 297][marten-append-lock]). No
lock covers all appends.

**Reader.** Projections and subscriptions read only up to the high-water mark.
A background agent of the async daemon moves the mark
([`async-daemon.md`, lines 70 to 78][marten-daemon-how]). The mark advances
contiguously and stops below the first gap
([`async-daemon.md`, lines 178 to 191][marten-gaps]). One SQL statement finds
the first gap, so that all values come from one snapshot
([`GapDetector.cs`][marten-gapdetector]).

When a gap stays open longer than `StaleSequenceThreshold` (3 s by default),
Marten runs a probe ([`HighWaterDetector.cs`, lines 460 to 545][marten-detector]).
The probe looks for a transaction that started before the gap was first seen
and that can still fill it: a lock on `mt_events` in `pg_locks`, an open
transaction in `pg_stat_activity`, or an xid in progress in
`pg_snapshot_xip(pg_current_snapshot())`
([`GapLivenessProbe.cs`][marten-probe]). While such a transaction exists, the
mark holds. When none exists, Marten skips the gap and records it in
`mt_high_water_skips`.

The option `UseTransactionEvidenceForGapSkipping` is `true` by default. With
`false`, Marten skips on time alone, as before 9.23. The option
`SkipStaleGapsDespiteLiveTransactionsAfter` skips after a time even when a
transaction is alive. It is off by default
([`ProjectionOptions.cs`, lines 75 to 92][marten-options]). Marten 10 can also
look for events that commit in a skipped range later, and rebuild some
projections ([`async-daemon.md`, lines 267 to 299][marten-late]).

**Tombstones.** When an append fails, Marten writes tombstone rows into the
positions that the failed transaction drew. This fills the gap early. The
tombstones can be written only after that transaction ended
([`appending.md`, lines 348 to 360][marten-tombstones]).

**Cost.** A background agent, polling every 250 ms to 1 s, a hold of 3 s or
more at each gap that fills slowly, and a probe that needs the right
privileges to see `pg_stat_activity` of other roles. The probe excludes
sessions that are idle in a transaction since before the gap, and the
advisory-lock sessions of the daemon itself. Each of these exclusions closed a
reported stall. The code comments refer to the Marten issues 4953, 5091, 5125,
and 5605.

**Fit.** Yes in the default mode. An application transaction
(`SessionOptions.ForTransaction()`) stalls readers from the draw of its
position until its commit. The time-only mode and the cap can lose an event.

### Message DB

Message DB is the PostgreSQL message store of the Eventide project. The
research read commit [`25da82b`][messagedb-repo].

**Position.** `global_position` is a `bigserial` column. The README states
that it can have gaps ([`README.md`, line 307][messagedb-readme]).

**Writers.** `write_message` calls `acquire_lock` first
([`write-message.sql`, line 16][messagedb-write]). `acquire_lock` takes
`pg_advisory_xact_lock` on a hash of the category of the stream
([`acquire-lock.sql`, line 12][messagedb-lock]). A commit of 2019 changed the
lock from one stream to one category, without a stated reason
([`2f5d23b`][messagedb-category-commit]).

**Reader.** The only reader across streams is `get_category_messages`. It
reads one category by `global_position`
([`get-category-messages.sql`, lines 36 to 38 and 103 to 104][messagedb-category]).
The research infers that the lock of the category keeps the order of that
reader. Message DB has no function that reads all messages.

**Fit.** For evan the scope of the reader is the whole log. A lock with the
same scope is the global lock that evan has today.

### SQLStreamStore

SQLStreamStore is a .NET stream store with a PostgreSQL provider. The research
read commit [`c55d9db`][sqlstreamstore-repo].

**Position.** `messages.position` takes its default from `messages_seq`
([`Tables.sql`, lines 29 to 45][sqlstreamstore-tables]). An append updates the
row of its stream, which locks that row until commit
([`AppendToStream.sql`, lines 160 to 163][sqlstreamstore-append]).

**Reader.** `ReadAllForwards` looks for a gap only when the page is the end of
the log. If it finds a gap, it waits `DefaultReloadInterval` (3000 ms) and
reads the page again one time. It then returns what it read
([`ReadonlyStreamStoreBase.cs`, lines 18 and 64 to 89][sqlstreamstore-gap]).

**Fit.** No. A transaction that is open longer than 3 s loses its event for a
reader that is at the end of the log.

### Python `eventsourcing`

The `eventsourcing` library for Python has a PostgreSQL recorder. The research
read commit [`d74f283`][eventsourcing-repo].

**Position.** `notification_id` is a `bigserial` column
([`streams.py`, line 280][eventsourcing-schema]).

**Writers.** Before the insert, the recorder runs
`LOCK TABLE ... IN EXCLUSIVE MODE` with a `lock_timeout`
([`streams.py`, lines 316 to 321][eventsourcing-lock]). The comment in the
code gives the reason: the insert order must be the commit order, so that
readers do not pass over gaps that fill later. `EXCLUSIVE` mode does not block
`SELECT` ([`streams.py`, lines 548 to 567][eventsourcing-reason]). The DCB
recorder takes the same lock ([`dcb.py`, lines 260 to 262][eventsourcing-dcb]).

**Fit.** Yes. It is the design of evan with a table lock instead of an
advisory lock.

### Commanded EventStore

Commanded EventStore is an Elixir event store on PostgreSQL. The research read
commit [`8722e16`][commanded-repo].

**Position.** Each append updates the row of the `$all` stream
(`stream_id = 0`) with `stream_version = stream_version + n`. It uses the old
value as the position of its events in `$all`
([`insert_events.sql.eex`, lines 106 to 115][commanded-insert]). The row lock
stays until commit, so appends run one at a time. A rollback also rolls back
the counter, so the positions have no gaps.

**Application transaction.** `append_to_stream` accepts a `conn:` option to
run in a transaction of the application ([`event_store.ex`, lines 181 to
197][commanded-conn]).

**Fit.** Yes, but it is a global lock, so it does not answer #74.

### Rails Event Store

Rails Event Store is a Ruby event store. The research read commit
[`0657640`][res-repo].

The default ActiveRecord repository takes no lock. The documentation states
that event 42 can commit while event 40 is still in a transaction, so a reader
that remembers the last id does not work
([`custom-repository.md`, lines 95 to 102][res-docs]). The opt-in
`PgLinearizedEventRepository` takes `pg_advisory_xact_lock` with one key in
each write transaction ([`pg_linearized_event_repository.rb`][res-linearized]).

**Fit.** The linearized repository is the design of evan. The default
repository can skip an event.

### Axon Framework

Axon Framework is a Java framework. The research read commit
[`bdb105f`][axon-repo]. On this commit, the gap tracking is in the JPA storage
engine.

**Reader.** The `GapAwareTrackingToken` saves the highest position and the
set of gaps below it. A reader returns an event that fills a gap when it
appears, after events with higher positions. The engine removes a gap from the
token when the event after the gap is older than `gapTimeout` (60 000 ms by
default), or when the gap is more than `maxGapOffset` (10 000) positions below
the highest position ([the configuration, lines 49 to 86][axon-config],
[`GapAwareTrackingTokenOperations.java`, lines 43 to 60][axon-clean]).

**Fit.** No. Two readers can see two orders, and a gap that is removed loses
its event.

### Akka Persistence JDBC

Akka Persistence JDBC is the JDBC journal of Akka. The research read commit
[`3960176`][akka-repo].

**Reader.** `JournalSequenceActor` tracks which ordering ids are visible, so
that `EventsByTag` does not skip a lower id that becomes visible later
([`JournalSequenceActor.scala`, lines 54 to 58][akka-actor]). A missing id is
treated as missing after `max-tries` (10) times `query-delay` (1 s)
([`reference.conf`, lines 440 to 449][akka-conf]).

**Fit.** No. A transaction open for more than 10 s loses its event.

### Eventuous

Eventuous is a .NET event sourcing library with a PostgreSQL store. The
research read commit [`6c4bc86`][eventuous-repo].

**Position.** `global_position` is an identity column
([`1_Schema.sql`][eventuous-schema]). An append locks the row of its stream
with `FOR UPDATE` ([`3_CheckStream.sql`, lines 11 to 16][eventuous-check]).

**Reader.** A subscription to all events holds at a gap. Three options control
the gap ([`SqlSubscriptionOptionsBase.cs`, lines 33 to 57][eventuous-options],
[`SqlSubscriptionBase.cs`, lines 178 to 205][eventuous-detect]):

- `GapAgeThresholdMs` (1 hour by default): the reader ignores a gap when the
  event after it is older than this time.
- `GapSkipTimeoutMs` (off by default): the reader skips a gap after this time.
- `GapHandlingTimeoutMs` (off by default): after this time, the reader inserts
  a tombstone row at the missing position, in the stream `__tombstones__`
  ([`PostgresSubscriptionBase.cs`, lines 48 to 60][eventuous-handle]).

The tombstone insert uses `OVERRIDING SYSTEM VALUE` and `ON CONFLICT DO
NOTHING` ([`9_TryInsertTombstone.sql`][eventuous-tombstone]). If a writer has
inserted a row at that position and is still open, the unique index makes the
tombstone insert wait for the writer. If the writer commits, the tombstone
does nothing, and the reader reads the event. If the writer rolled back, the
tombstone fills the gap. If the writer has drawn the position but has not yet
inserted its row, the tombstone wins, and the insert of the writer fails with
a unique violation. Then the append fails, and no event is lost. This analysis
comes from the code and the rules of unique indexes. The research did not test
it.

**Fit.** The tombstone technique fits: it loses no event, and it gives proof
that a gap is dead without `pg_locks`. Its costs are that the reader writes to
the log and that the log holds rows that readers must ignore. The default of
`GapAgeThresholdMs` can lose an event of a transaction that is open for more
than 1 hour.

### Disintegrate

Disintegrate is a Rust library for event sourcing with a PostgreSQL store. It
uses a query to guard a decision, as evan does. The research read commit
[`c62981a`][disintegrate-repo].

**Writers.** An append sets `SERIALIZABLE`, then calls
`event_store_begin_epoch()` ([`event_store.rs`, lines 87 to 130][disintegrate-append]).
That function reads `last_value` of the sequence and takes three shared
transaction-level advisory locks: one marks the database, and two hold the
lower and upper 32 bits of that value
([`fn_event_store_begin_epoch.sql`][disintegrate-begin]). Shared locks do not
conflict with each other, so writers do not wait for each other.

**Reader.** `event_store_current_epoch()` reads the highest committed
`event_id` and the lowest value that a writer in flight recorded in
`pg_locks`. It returns the lower of the two
([`fn_event_store_current_epoch.sql`][disintegrate-epoch]). The reader returns
only events at or below the epoch, and saves the epoch as its place
([`event_store.rs`, lines 140 to 200][disintegrate-read]). A writer draws its
positions after it recorded its value, so its positions are above the value.

**Possible fault.** The read statement calls the epoch function. The function
is `VOLATILE` PL/pgSQL, so under `READ COMMITTED` each of its statements takes
a new snapshot, later than the snapshot of the read. The listener reads in a
transaction at the default level ([`listener.rs`, line 524][disintegrate-listener]).
A writer that commits between the two snapshots, with a position below the
epoch, is then not in the read and not in the epoch. The research found this
by reading. It did not reproduce it.

**Fit.** Yes. It keeps one number as the place, and an application
transaction stalls readers only from the start of the append until commit.
This is the design that the leaning of #74 describes.

### Emmett and Watermill

Emmett is a Node.js event store library. The research read commit
[`22ee5f4`][emmett-repo].

**Writers.** Each message row has `global_position` from a sequence and
`transaction_id XID8 NOT NULL` ([`tables.ts`, lines 49 to 50][emmett-tables]).
The append function sets it with `pg_current_xact_id()`
([`appendToStream.ts`, line 83][emmett-append]). An append locks only its
stream row. No lock covers all appends.

**Reader.** The reader reads rows with
`transaction_id < pg_snapshot_xmin(pg_current_snapshot())`, ordered by
`(transaction_id, global_position)`
([`readMessagesBatch.ts`, lines 85 to 117][emmett-read]). A transaction with an
xid below xmin has ended, and each new transaction gets a higher xid. Thus no
row can appear later below a place that the reader saved. The checkpoint saves
the pair ([`tables.ts`, line 71][emmett-checkpoint],
[`1_1_0.migration.ts`, line 10][emmett-migration]).

**Cost.** The order of the log is the order of the xids, not of the positions
and not of the commits. A transaction gets its xid at its first write, so a
transaction of the application that wrote other rows earlier has an early
xid. Any transaction on the server that has an xid holds xmin back, also in
another database ([PostgreSQL: snapshot functions][pg-snapshot]). Marten
reports the same server-wide scope for the in-progress list of a snapshot
([`GapLivenessProbe.cs`][marten-probe], Marten issue 5605 in its comments).

Watermill, a Go library for messages, uses the same technique in its
PostgreSQL schema adapter
([`schema_adapter_postgresql.go`, lines 59, 99, and 184 to 201][watermill-schema],
commit [`a42bd73`][watermill-repo]).

**Fit.** Yes, if evan accepts a pair as the saved position and a stall from
any long writing transaction on the server.

### PgQ

PgQ is the queue of the Skytools project, in PL/pgSQL. The research read
commit [`77055f8`][pgq-repo].

**Writers.** Each event row has `ev_txid` with the default `txid_current()`
([`tables.sql`, line 189][pgq-tables]). Writers take no lock.

**Ticker.** A background process (`pgqd`) calls the ticker, which saves a
snapshot of the transactions as a tick.

**Reader.** A batch is the set of events whose xid is visible in the snapshot
of tick N and not visible in the snapshot of tick N-1
([`pgq.batch_event_sql.sql`, lines 14 to 38 and 101 to 118][pgq-batch]). A
consumer saves the last tick that it finished.

**Cost.** A ticker process, a delay of up to one tick interval, and the order
(tick, position) instead of the position.

**Fit.** Yes. It is the only design in this research where a long transaction
does not stall the events of other transactions. Its events come in the batch
of the tick after its commit. The order of the log is then the order of
commit, in steps of one tick, which is close to the meaning of "order of
recording".

## Skipped Candidates

- KurrentDB (EventStoreDB): not on PostgreSQL.
- Watermill: same technique as Emmett, so it has no section of its own.
- Equinox: its PostgreSQL stores use Message DB or SQLStreamStore, so it adds
  nothing new.

## Sources of PostgreSQL Behavior

- [Sequence functions][pg-sequence]: `nextval` is never rolled back.
- [Snapshot information functions][pg-snapshot]: `pg_current_snapshot`,
  `pg_snapshot_xmin`, `pg_snapshot_xip`, and `pg_current_xact_id`.
- [`pg_locks`][pg-locks]: the view of the lock manager that Marten and
  Disintegrate read.

[akka-actor]: https://github.com/akka/akka-persistence-jdbc/blob/39601760b7919e4c0a52027797c6ec62f95f90d9/core/src/main/scala/akka/persistence/jdbc/query/JournalSequenceActor.scala#L54-L58
[akka-conf]: https://github.com/akka/akka-persistence-jdbc/blob/39601760b7919e4c0a52027797c6ec62f95f90d9/core/src/main/resources/reference.conf#L440-L449
[akka-repo]: https://github.com/akka/akka-persistence-jdbc/tree/39601760b7919e4c0a52027797c6ec62f95f90d9
[axon-clean]: https://github.com/AxonFramework/AxonFramework/blob/bdb105fe8b6bf2290090fc49e9be58259f91b343/eventsourcing/src/main/java/org/axonframework/eventsourcing/eventstore/jpa/GapAwareTrackingTokenOperations.java#L43-L60
[axon-config]: https://github.com/AxonFramework/AxonFramework/blob/bdb105fe8b6bf2290090fc49e9be58259f91b343/eventsourcing/src/main/java/org/axonframework/eventsourcing/eventstore/jpa/AggregateBasedJpaEventStorageEngineConfiguration.java#L49-L86
[axon-repo]: https://github.com/AxonFramework/AxonFramework/tree/bdb105fe8b6bf2290090fc49e9be58259f91b343
[commanded-conn]: https://github.com/commanded/eventstore/blob/8722e16a7c572229af993ed7e588bfafe76b9842/lib/event_store.ex#L181-L197
[commanded-insert]: https://github.com/commanded/eventstore/blob/8722e16a7c572229af993ed7e588bfafe76b9842/lib/event_store/sql/statements/insert_events.sql.eex#L106-L115
[commanded-repo]: https://github.com/commanded/eventstore/tree/8722e16a7c572229af993ed7e588bfafe76b9842
[disintegrate-append]: https://github.com/disintegrate-es/disintegrate/blob/c62981aec588084e0845d2532e7cd555b8c01328/disintegrate-postgres/src/event_store.rs#L87-L130
[disintegrate-begin]: https://github.com/disintegrate-es/disintegrate/blob/c62981aec588084e0845d2532e7cd555b8c01328/disintegrate-postgres/src/event_store/sql/fn_event_store_begin_epoch.sql
[disintegrate-epoch]: https://github.com/disintegrate-es/disintegrate/blob/c62981aec588084e0845d2532e7cd555b8c01328/disintegrate-postgres/src/event_store/sql/fn_event_store_current_epoch.sql
[disintegrate-listener]: https://github.com/disintegrate-es/disintegrate/blob/c62981aec588084e0845d2532e7cd555b8c01328/disintegrate-postgres/src/listener.rs#L520-L530
[disintegrate-read]: https://github.com/disintegrate-es/disintegrate/blob/c62981aec588084e0845d2532e7cd555b8c01328/disintegrate-postgres/src/event_store.rs#L140-L200
[disintegrate-repo]: https://github.com/disintegrate-es/disintegrate/tree/c62981aec588084e0845d2532e7cd555b8c01328
[emmett-append]: https://github.com/event-driven-io/emmett/blob/22ee5f49507fd22002786a2f239f66004e04aa08/src/packages/emmett-postgresql/src/eventStore/schema/appendToStream.ts#L83
[emmett-checkpoint]: https://github.com/event-driven-io/emmett/blob/22ee5f49507fd22002786a2f239f66004e04aa08/src/packages/emmett-postgresql/src/eventStore/schema/tables.ts#L71
[emmett-migration]: https://github.com/event-driven-io/emmett/blob/22ee5f49507fd22002786a2f239f66004e04aa08/src/packages/emmett-postgresql/src/eventStore/schema/migrations/1_1_0/1_1_0.migration.ts#L10
[emmett-read]: https://github.com/event-driven-io/emmett/blob/22ee5f49507fd22002786a2f239f66004e04aa08/src/packages/emmett-postgresql/src/eventStore/schema/readMessagesBatch.ts#L85-L117
[emmett-repo]: https://github.com/event-driven-io/emmett/tree/22ee5f49507fd22002786a2f239f66004e04aa08
[emmett-tables]: https://github.com/event-driven-io/emmett/blob/22ee5f49507fd22002786a2f239f66004e04aa08/src/packages/emmett-postgresql/src/eventStore/schema/tables.ts#L49-L50
[eventsourcing-dcb]: https://github.com/pyeventsourcing/eventsourcing/blob/d74f2831597afcb749bec6264a2dd1151571dedd/eventsourcing/postgres/dcb.py#L260-L262
[eventsourcing-lock]: https://github.com/pyeventsourcing/eventsourcing/blob/d74f2831597afcb749bec6264a2dd1151571dedd/eventsourcing/postgres/streams.py#L316-L321
[eventsourcing-reason]: https://github.com/pyeventsourcing/eventsourcing/blob/d74f2831597afcb749bec6264a2dd1151571dedd/eventsourcing/postgres/streams.py#L548-L567
[eventsourcing-repo]: https://github.com/pyeventsourcing/eventsourcing/tree/d74f2831597afcb749bec6264a2dd1151571dedd
[eventsourcing-schema]: https://github.com/pyeventsourcing/eventsourcing/blob/d74f2831597afcb749bec6264a2dd1151571dedd/eventsourcing/postgres/streams.py#L280
[eventuous-check]: https://github.com/Eventuous/eventuous/blob/6c4bc8617feec559baec221fb4efc8cf047b90e5/src/Postgres/src/Eventuous.Postgresql/Scripts/3_CheckStream.sql#L11-L16
[eventuous-detect]: https://github.com/Eventuous/eventuous/blob/6c4bc8617feec559baec221fb4efc8cf047b90e5/src/Relational/src/Eventuous.Sql.Base/Subscriptions/SqlSubscriptionBase.cs#L178-L205
[eventuous-handle]: https://github.com/Eventuous/eventuous/blob/6c4bc8617feec559baec221fb4efc8cf047b90e5/src/Postgres/src/Eventuous.Postgresql/Subscriptions/PostgresSubscriptionBase.cs#L48-L60
[eventuous-options]: https://github.com/Eventuous/eventuous/blob/6c4bc8617feec559baec221fb4efc8cf047b90e5/src/Relational/src/Eventuous.Sql.Base/Subscriptions/SqlSubscriptionOptionsBase.cs#L33-L57
[eventuous-repo]: https://github.com/Eventuous/eventuous/tree/6c4bc8617feec559baec221fb4efc8cf047b90e5
[eventuous-schema]: https://github.com/Eventuous/eventuous/blob/6c4bc8617feec559baec221fb4efc8cf047b90e5/src/Postgres/src/Eventuous.Postgresql/Scripts/1_Schema.sql
[eventuous-tombstone]: https://github.com/Eventuous/eventuous/blob/6c4bc8617feec559baec221fb4efc8cf047b90e5/src/Postgres/src/Eventuous.Postgresql/Scripts/9_TryInsertTombstone.sql
[evan-append]: ../crates/evan-postgres/src/transactional_append/mod.rs
[evan-lock]: ../crates/evan-postgres/src/lock.rs
[evan-log]: ../crates/evan/src/log/mod.rs
[evan-subscription]: ../crates/evan/src/subscription/mod.rs
[marten-append-lock]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/docs/events/appending.md?plain=1#L286-L297
[marten-daemon-how]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/docs/events/projections/async-daemon.md?plain=1#L70-L78
[marten-detector]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/src/Marten/Events/Daemon/HighWater/HighWaterDetector.cs#L460-L545
[marten-gapdetector]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/src/Marten/Events/Daemon/HighWater/GapDetector.cs#L35-L53
[marten-gaps]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/docs/events/projections/async-daemon.md?plain=1#L178-L224
[marten-late]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/docs/events/projections/async-daemon.md?plain=1#L267-L299
[marten-options]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/src/Marten/Events/Projections/ProjectionOptions.cs#L75-L92
[marten-probe]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/src/Marten/Events/Daemon/HighWater/GapLivenessProbe.cs#L10-L68
[marten-repo]: https://github.com/JasperFx/marten/tree/c44cf543854f4a272e09457aea1cbdd932baf590
[marten-tombstones]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/docs/events/appending.md?plain=1#L348-L360
[messagedb-category]: https://github.com/message-db/message-db/blob/25da82b044f94416202ac3daa1866791b385badc/database/functions/get-category-messages.sql#L22-L104
[messagedb-category-commit]: https://github.com/message-db/message-db/commit/2f5d23b343b0038c23e4ca9a7629772e9b18ae8c
[messagedb-lock]: https://github.com/message-db/message-db/blob/25da82b044f94416202ac3daa1866791b385badc/database/functions/acquire-lock.sql#L12
[messagedb-readme]: https://github.com/message-db/message-db/blob/25da82b044f94416202ac3daa1866791b385badc/README.md?plain=1#L307
[messagedb-repo]: https://github.com/message-db/message-db/tree/25da82b044f94416202ac3daa1866791b385badc
[messagedb-write]: https://github.com/message-db/message-db/blob/25da82b044f94416202ac3daa1866791b385badc/database/functions/write-message.sql#L16
[pg-locks]: https://www.postgresql.org/docs/current/view-pg-locks.html
[pg-sequence]: https://www.postgresql.org/docs/current/functions-sequence.html
[pg-snapshot]: https://www.postgresql.org/docs/current/functions-info.html#FUNCTIONS-PG-SNAPSHOT
[pgq-batch]: https://github.com/pgq/pgq/blob/77055f8267b86f0443e4257425d52bf1c3595a5c/functions/pgq.batch_event_sql.sql#L14-L118
[pgq-repo]: https://github.com/pgq/pgq/tree/77055f8267b86f0443e4257425d52bf1c3595a5c
[pgq-tables]: https://github.com/pgq/pgq/blob/77055f8267b86f0443e4257425d52bf1c3595a5c/structure/tables.sql#L189
[res-docs]: https://github.com/RailsEventStore/rails_event_store/blob/06576408620104426144e2495c5b9d7a5f23ede4/railseventstore.org/docs/advanced-topics/custom-repository.md?plain=1#L95-L102
[res-linearized]: https://github.com/RailsEventStore/rails_event_store/blob/06576408620104426144e2495c5b9d7a5f23ede4/ruby_event_store-active_record/lib/ruby_event_store/active_record/pg_linearized_event_repository.rb#L6-L10
[res-repo]: https://github.com/RailsEventStore/rails_event_store/tree/06576408620104426144e2495c5b9d7a5f23ede4
[sqlstreamstore-append]: https://github.com/SQLStreamStore/SQLStreamStore/blob/c55d9db469ea00ee3cb44dd2efac46041061eef9/src/SqlStreamStore.Postgres/PgSqlScripts/AppendToStream.sql#L160-L163
[sqlstreamstore-gap]: https://github.com/SQLStreamStore/SQLStreamStore/blob/c55d9db469ea00ee3cb44dd2efac46041061eef9/src/SqlStreamStore/Infrastructure/ReadonlyStreamStoreBase.cs#L64-L89
[sqlstreamstore-repo]: https://github.com/SQLStreamStore/SQLStreamStore/tree/c55d9db469ea00ee3cb44dd2efac46041061eef9
[sqlstreamstore-tables]: https://github.com/SQLStreamStore/SQLStreamStore/blob/c55d9db469ea00ee3cb44dd2efac46041061eef9/src/SqlStreamStore.Postgres/PgSqlScripts/Tables.sql#L29-L45
[watermill-repo]: https://github.com/ThreeDotsLabs/watermill-sql/tree/a42bd731af16f29ad0f84465355c5d325c5a816e
[watermill-schema]: https://github.com/ThreeDotsLabs/watermill-sql/blob/a42bd731af16f29ad0f84465355c5d325c5a816e/pkg/sql/schema_adapter_postgresql.go#L59-L201
