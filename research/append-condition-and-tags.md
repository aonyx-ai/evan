# How Event Stores on PostgreSQL Check an Append Condition and Index Tags

Research for issue aonyx-ai/evan#76. Sources were read on 2026-12-16. Each link is pinned to the commit or tag that was read. A statement marked "inference" is my reading of the code and was not tested.

## Summary

The stores fall into three families by how they find a conflicting event:

1. **Scan the log through an index on the event row.** The tags sit in a `TEXT[]`, `jsonb`, or `hstore` column with a GIN index, and the condition is `NOT EXISTS (SELECT 1 ... WHERE position > $after AND type ... AND tags @> ...)`. This is the design of `evan-postgres`, the Doctrine adapter of wwwision/dcb-eventstore, Kraken's `@dcb-es/event-store-postgres`, sliceworkz/eventstore, go-crablet, ts-effect-crablet, happenstance, and the staging buffer of collie. Three of these authors document the same planner fault that production showed in `evan-postgres`, and each works around it in a different way (a derived table, a fixed plan, or an ordered probe).
2. **Scan a separate tags table through a B-tree.** One row for each (tag, position), with a B-tree on `(tag, position)`. The condition seeks the tag and reads only positions after the cursor. This is the design of the Python `eventsourcing` library (whose author moved away from array/GIN and from tsvector/GIN after measuring both), AxonIQ's PostgreSQL engine, collie, Marten's `TagTables` mode, and Sekiban. Disintegrate is a variant: one B-tree column for each kind of identifier.
3. **Do not scan the log at all.** Keep one row for each tag (or tag hash) that records the last position or a version, lock that row, and compare. Marten (`mt_dcb_tag_version`), Sekiban (`dcb_tag_heads`), and AxonIQ (`consistency_tags`, a fixed table of 2^20 hash slots, with a precise fallback scan) do this. The cost of the check then depends on the number of tags in the condition, not on the size of the log.

Two appends with different conditions run at the same time in the stores that lock per (type, tag) with advisory locks (collie staging mode, Kraken, ts-effect-crablet), per tag row with row locks (Marten, Sekiban, AxonIQ), per stream (sliceworkz, across streams only), or with `SERIALIZABLE` (Disintegrate, happenstance). They do not in the stores that take one lock for every conditional append: `evan-postgres`, the Doctrine adapter, `eventsourcing`, factcast, collie in its global mode, and UmaDB (single writer). Every design that lets appends run in parallel also needs an answer to log order; that answer belongs to the sibling ticket, and each section below gives it in one line only.

## The Current Design of `evan-postgres`

For a precise comparison, from `crates/evan-postgres` at commit `0235a48`:

- Table `evan_events (position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY, id UUID UNIQUE, kind TEXT COLLATE "C", tags TEXT[] COLLATE "C", payload BYTEA, ...)`, a B-tree `evan_events_kind_position_idx (kind, position)`, and a GIN `evan_events_tags_idx (tags)` with the default `fastupdate = on` (`migrations/0001_create_log.sql`).
- The condition (`src/condition.rs`, `src/guard.rs`) is one statement: `INSERT INTO evan_events (...) SELECT $1, ... WHERE NOT EXISTS (SELECT 1 FROM evan_events WHERE position > $p AND (FALSE OR (kind = ANY($k1) AND tags @> $t1) OR ...)) AND ($p = 0 OR EXISTS (SELECT 1 FROM evan_events WHERE position = $p)) ON CONFLICT (id) DO NOTHING`.
- Atomicity: `BEGIN ISOLATION LEVEL READ COMMITTED`, then `pg_advisory_xact_lock(0x6576616E)` as its own statement, then the insert (`src/lock.rs`). The insert takes its snapshot after the lock is granted, so it sees every append that committed before.
- Two shapes reach this statement: the guard of a selection (`position > ` the end of the read) and `append_in_transaction_unless_selected`, which passes position 0 and so checks the whole history (`src/transactional_append/mod.rs`).
- Concurrency: none between appends. Every append waits for the one lock.

### Why the Planner Chooses a Sequential Scan

The PostgreSQL source confirms the explanation in the ticket:

- For an `EXISTS` sublink the planner sets `tuple_fraction = 1.0; /* just like a LIMIT 1 */` ([subselect.c][pg-subselect]). For an anti join the cost model assumes that "the executor will stop after the first match" ([costsize.c][pg-costsize]).
- GIN has no `amgettuple`, only `amgetbitmap` ([ginutil.c][pg-ginutil]), so a GIN path is always a bitmap scan, whose whole index cost is paid before the first row. The GIN cost estimate adds every pending-list page to that start cost: `entryPagesFetched = numPendingPages;` ([selfuncs.c][pg-selfuncs]).
- A sequential scan has a start cost near zero. With a goal of one row, it wins whenever the planner expects a match early in the table. A condition expects no match, so the scan reads the whole table.

## Doctrine Adapter of wwwision/dcb-eventstore (PHP)

Source: [`DoctrineEventStore.php`][doctrine-store] and [`docs/decisions.md`][doctrine-decisions] at commit `3ea12ce`.

- **Tables and tag index.** One table: `sequence_number` (auto-increment primary key), `type VARCHAR`, `data TEXT`, `metadata jsonb`, `tags jsonb`, `recorded_at`. Indexes: B-tree on `(type)` and on `(type, sequence_number)`, and on PostgreSQL `CREATE INDEX ... USING gin (tags jsonb_path_ops)`.
- **Condition statement.** Assembled from the code: `INSERT INTO t (type, data, metadata, tags, recorded_at) SELECT * FROM (SELECT ... UNION ALL ...) new_events WHERE NOT EXISTS (SELECT 1 FROM t events INNER JOIN (SELECT sequence_number FROM (<criterion 1> UNION ALL <criterion 2> ...) h GROUP BY h.sequence_number) eh ON eh.sequence_number = events.sequence_number WHERE events.sequence_number > :highestSequenceNumber)`, where each criterion is `SELECT sequence_number FROM t events WHERE sequence_number > :highestSequenceNumber AND type IN (:types) AND tags @> :tags::jsonb`.
- **What makes check and insert one step.** `BEGIN ISOLATION LEVEL READ COMMITTED; SET LOCAL lock_timeout = '30s'; SELECT pg_advisory_xact_lock(hashtextextended('dcb_<table>', 0));` then the insert, then `COMMIT`. The decision record states why `READ COMMITTED`: "A lock statement inside a `SERIALIZABLE` transaction would take the snapshot before waiting for the lock". This is the same design as `evan-postgres`.
- **Speed with a large log.** The authors publish numbers for PostgreSQL 17 with 5,000,000 events in local Docker. "Append condition, 2 items with type and tag, `after` head - 1000": 21 ms before, 0.8 ms after the position was pushed into each criterion. "Append condition, `onlyLastEvent` with tag": 302 ms to 12.5 ms. They rejected a plain `WHERE` clause because "databases walk the primary key if they expect a match soon": "Tag without matches, backwards, `limit: 1`" took 1143 ms with `WHERE` against 0.5 ms with the derived table. With `ORDER BY` and `LIMIT` on a tag criterion, "a tag without matches, read backwards with `limit: 1`, took 11.5s instead of 0.4ms". Throughput with the lock: about 590 conditional appends per second with 16 PHP processes.
- **Planner note.** Inference: the `GROUP BY` over the `UNION ALL` makes the planner plan each criterion for all its rows, so the one-row goal of `NOT EXISTS` does not reach the GIN scans. This is the likely reason why the derived table avoids the plan that `evan-postgres` gets.
- **Concurrent appends with disjoint conditions.** No. One advisory lock for each table.

## Disintegrate (Rust)

Source: [`event_store.rs`][disintegrate-store], [`query.rs`][disintegrate-query], [`migrator.rs`][disintegrate-migrator], and [`postgres.md`][disintegrate-docs] at commit `c62981a` (version 4.0.1).

- **Tables and tag index.** No tag list. Each `#[id]` field of an event becomes a column of the `event` table with a partial B-tree: `CREATE INDEX IF NOT EXISTS idx_event_<column> ON event (<column>) WHERE <column> IS NOT NULL`. Also a B-tree on `event_type`. A migration replaced hash indexes with B-trees "to improve performance".
- **Condition statement.** `SELECT EXISTS (SELECT 1 FROM event WHERE (event_id > $origin AND ((event_type = $1 AND cart_id = $2) OR ...)) OR ...)` built by `push_stream_query`, then a separate `INSERT`.
- **What makes check and insert one step.** `SET TRANSACTION ISOLATION LEVEL SERIALIZABLE`; a `40001` at commit becomes `Error::Concurrency`. No lock. Version 3 used a different design: an `event_sequence` table whose rows a conditional append claimed with `UPDATE ... SET consumed = consumed + 1 ... FOR UPDATE` under a check `consumed <= 1` ([v3.0.0 event_store.rs][disintegrate-v3]).
- **Ordering, one line.** Readers stop at the lowest position that an in-flight writer holds, found through shared advisory locks in `pg_locks` (`event_store_current_epoch`).
- **Speed with a large log.** No numbers published.
- **Concurrent appends with disjoint conditions.** Yes, by serializable snapshot isolation (SSI). Inference: false conflicts depend on the plan, because SSI locks the index pages that the check reads. A check that walks the primary key for `event_id > $origin` locks the tail of that index, which every insert touches.

## The `eventsourcing` Library (Python)

Source: [`eventsourcing/postgres/dcb.py`][es-dcb] at commit `d74f283`, and the documentation of version 9.5.9: [`dcb.rst`][es-dcb-docs] and [the speedrun report][es-speedrun].

- **Tables and tag index.** Events table with `id bigserial`, `type`, `data`, `tags text[]` (kept, but not indexed), and a unique B-tree `(id) INCLUDE (type)` and a B-tree `(type, id)`. A separate tags table `(tag text, id bigint REFERENCES events(id))` with a B-tree `(tag, id)`. Each append inserts the tag rows in the same statement.
- **Condition statement.** A PL/pgSQL function runs a CTE: `tagged_matches AS (SELECT t.id, ri.types FROM raw_items ri JOIN tags t ON t.tag = ANY(ri.tags) WHERE cardinality(ri.tags) > 0 AND t.id > COALESCE(after_id, 0) GROUP BY t.id, ri.ordinality, ri.tags, ri.types HAVING COUNT(DISTINCT t.tag) = cardinality(ri.tags))`, then a join to the events table that filters by type with `LIMIT 1`, and a `LATERAL` probe of `(type, id)` for items without tags. The result goes into `conflict_exists`, and the insert follows only if it is false.
- **What makes check and insert one step.** `SET LOCAL lock_timeout`; `LOCK TABLE events IN EXCLUSIVE MODE` in the same function. Readers can still read.
- **Speed with a large log.** The authors write: "At first, an attempt was made to use GIN indexes in PostgreSQL, with both array operators and then with text vectors ... It is commonly experienced to be slow with any significant volume of recorded events." The array version "simply didn't work very well, grinding to a virtual halt after only a modest volume of recorded events" (no numbers). The tsvector/GIN version fell from 2,144 to about 170 operations per second within 8,040 events, and "a few operations per second with 5 million stored events". The tags table version held about 2,880 operations per second over 57,720 events, and "the database typically executes conditional appends in 100-200 μs with millions of recorded events". Their explanation: "tags tend to have high cardinality, whereas type strings tend to have low cardinality ... Mixing these up in an SQL select statement causes the PostgreSQL query planner to find sub-optimal solutions." The check and the insert are two statements in one function "so each can be planned separately".
- **Concurrent appends with disjoint conditions.** No. One table lock.

## sliceworkz/eventstore (Java)

Source: [`PostgresEventStorageImpl.java`][sw-impl] and [`ensure-schema.sql`][sw-schema] at commit `1a03d56`, and [`append-lock-hold.md`][sw-lock-doc].

- **Tables and tag index.** One table with `event_position BIGSERIAL`, `event_tx xid8 DEFAULT pg_current_xact_id()`, `stream_context`, `stream_purpose`, `event_type`, `event_tags TEXT[]`. Tag indexes: `USING GIN (event_tags)` and, with `btree_gin`, `USING GIN (stream_context, stream_purpose, event_tags)`. Order indexes: B-tree `(stream_context, stream_purpose, event_tx, event_position)` and others.
- **Condition statement.** Two shapes. With a cursor: `INSERT ... WHERE (SELECT event_position FROM events WHERE <stream scope> AND (event_tx, event_position) > (?, ?) AND (event_type IN (...) AND event_tags @> ARRAY[...]::text[]) ORDER BY event_tx, event_position LIMIT 1) IS NULL`. Without a cursor: `WHERE NOT EXISTS (SELECT 1 FROM events WHERE ...)`, with server-side preparation turned off for that statement.
- **What makes check and insert one step.** `SET LOCAL lock_timeout; SELECT pg_advisory_xact_lock(?)` with a key per stream (context and purpose), as its own statement before the insert, at `READ COMMITTED`. The authors explain why the key is the stream and not the filter: "two filters that overlap without being equal (say tag `A` versus tags `A + B`) hash to different keys, so they would not exclude each other".
- **Ordering, one line.** Reads and the cursor compare `(event_tx, event_position)` and admit only `event_tx < pg_snapshot_xmin(pg_current_snapshot())`, so the condition compares the same tuple.
- **Speed with a large log.** From the comments in the code: the `NOT EXISTS` through the tag index "collect[s] every event the boundary's entity ever had ... measured ~44 ms against a 17.000-event entity on a ten-million-event store". "A `NOT EXISTS` is priced by how soon a row is expected to turn up, while a DCB check expects no rows": at ten million events "the cached plan settles into a whole-table sequential scan (~1.16 s per append) while a 0.06 ms custom plan sits unused", and planned from its bound values the statement "measures 2.42 ms/op". The ordered probe costs "~0.2 µs per event" after the cursor. A wider order index made the cached check take 56 ms against 0.02 ms on a 500,000-event table. Committed benchmark runs are in [`sliceworkz-eventstore-benchmark/results`][sw-results].
- **Concurrent appends with disjoint conditions.** Only when they are in different streams. Within a stream, all conditional appends wait for each other.

## collie (Go)

Source: [`postgres/postgres.go`][collie-pg], [`postgres/README.md`][collie-readme], and [`docs/benchmark.md`][collie-bench] at commit `dc4ce96`.

- **Tables and tag index.** `events` (`sequence_number` primary key, `type`, `tags jsonb`), a B-tree `(type, sequence_number)`, and a tags table `event_tags (key, value, sequence_number)` whose primary key is the seek index. A `staging` table with `USING GIN (tags jsonb_path_ops)` holds appends that are not yet in `events`.
- **Condition statement.** For each condition item: `EXISTS (SELECT 1 FROM jsonb_array_elements(item->'tags') AS qt JOIN event_tags t ON t.key = qt->>'key' AND t.value = qt->>'value' AND t.sequence_number > v_after WHERE <type matches through events> GROUP BY t.sequence_number HAVING count(*) = jsonb_array_length(item->'tags'))`, an events-by-type probe for an item without tags, and in staging mode also `EXISTS (SELECT 1 FROM staging s WHERE <type> AND s.tags @> ...)`.
- **What makes check and insert one step.** A `VOLATILE` PL/pgSQL function at `READ COMMITTED` takes the locks first, so the check statement takes a fresh snapshot. Global mode: one `pg_advisory_xact_lock`. Staging mode (the default): one `pg_advisory_xact_lock` for each FNV-1a hash of (event type, tag key, tag value), from the condition and from the new events, in sorted order. A condition item without a type or a tag is refused with `ErrUnkeyableCondition`.
- **Ordering, one line.** In staging mode, appends go to `staging`, and one leader-elected flusher moves them to `events` in order, so a read sees an append only after the next flush (5 ms by default).
- **Speed with a large log.** 10,000,000 events on hosted servers with about 11 ms round trip: the global lock gave 1,250 to 1,580 appends per second and did not grow with cores; per-boundary locks reached about 6,900 per second; staging reached about 5,000 per second at 768 clients on 32 cores, "≈15× global". At 100,000,000 events the rates held, because "`condition=check` short-circuits on the PK regardless of history depth".
- **Concurrent appends with disjoint conditions.** Yes in staging mode; no in global mode.

## Kraken `@dcb-es/event-store-postgres` (TypeScript)

Source: [`ensureInstalled.ts`][kraken-install], [`advisoryLocks.ts`][kraken-locks], and [`design.md`][kraken-design] at commit `dd410be`.

- **Tables and tag index.** One table: `sequence_position BIGSERIAL`, `type TEXT COLLATE "C"`, `tags TEXT[]`, `payload TEXT`. Indexes: B-tree `(type COLLATE "C", sequence_position DESC)` and `USING GIN(tags) WITH (fastupdate=off)`.
- **Condition statement.** One condition: `PERFORM 1 FROM t e WHERE e.type = p_cond_types[1] AND e.tags @> ... AND e.sequence_position > p_cond_after[1] AND e.sequence_position <= v_hwm LIMIT 1`. Several conditions: a `MATERIALIZED` CTE of the conditions and `WHERE EXISTS (SELECT 1 FROM t e WHERE e.tags @> c.ctags AND e.type = c.ctype AND ...)`, run after `SET LOCAL enable_hashjoin = off; SET LOCAL enable_mergejoin = off; SET LOCAL plan_cache_mode = force_generic_plan;`.
- **What makes check and insert one step.** In one PL/pgSQL function: exclusive advisory locks on each (type, tag) leaf key from the condition and from the events, shared locks on a type intent key and a global intent key, all in sorted order. Every condition item must have a type and a tag. A row-lock variant on a `_lock_scopes` table exists for RDS Proxy.
- **Ordering, one line.** A reader takes the opposite lock modes on the same keys to wait out in-flight writers in its scope, then reads `pg_sequence_last_value` as a high-water mark.
- **Speed with a large log.** No numbers published. The GIN index is built with `fastupdate=off`, which removes the pending list from the cost estimate above.
- **Concurrent appends with disjoint conditions.** Yes, when they share no (type, tag) pair.

## go-crablet and ts-effect-crablet (Go and TypeScript)

Sources: go-crablet [`schema.sql`][crablet-schema], [`append.go`][crablet-append], and [`performance-local.md`][crablet-perf] at commit `75cc2d7`; ts-effect-crablet [`V2__crablet_append.sql`][tscrablet-append] at commit `9ffae87`.

- **Tables and tag index.** Both: `tags TEXT[]` with `USING GIN (tags)`, a `transaction_id xid8` column, and a B-tree `(transaction_id, position)`.
- **Condition statement (go-crablet).** `SELECT COUNT(*) FROM events e WHERE ((p_event_types IS NULL OR e.type = ANY(p_event_types)) AND (p_condition_tags IS NULL OR e.tags @> p_condition_tags)) AND (<after cursor on (transaction_id, position)>) AND e.transaction_id < pg_snapshot_xmin(pg_current_snapshot()) LIMIT 1`. `extractConditionPrimitives` merges the types and tags of all items into one list each, so several items become one item with all tags.
- **What makes check and insert one step (go-crablet).** Inference: nothing. The default isolation for appends is `READ COMMITTED` (`constructors.go`), and I found no lock. Two appends with the same condition can both pass the check.
- **ts-effect-crablet.** Locks each (type, tag) pair of the events and of the condition with `pg_advisory_xact_lock` in sorted order, at `READ COMMITTED`, and then checks `EXISTS (... e.tags @> v_tags ...)` in a later statement.
- **Speed with a large log.** go-crablet publishes 1,134 to 1,286 conditional appends per second for one user, but with only 100 past events. No large-log numbers.
- **Concurrent appends with disjoint conditions.** go-crablet: yes, but without a guarantee for equal conditions (inference). ts-effect-crablet: yes, per (type, tag).

## happenstance (Rust)

Source: [`event_store.rs`][hap-store], [`query_sql.rs`][hap-query], and [`0001_event_log.sql`][hap-schema] of `happenstance-postgres` at commit `331fef0`.

- **Tables and tag index.** `event (position bigint PRIMARY KEY, event_type, tags text[], xact_id xid8 DEFAULT pg_current_xact_id(), ...)`, `USING gin (tags)` with the default `fastupdate`, and a B-tree `(event_type, position)`. "Why `@>` and not a join table": tags are sorted and unique, so containment "expresses ... in one operator against one GIN index".
- **Condition statement.** The same predicate as the read: `((event_type IN ($1) AND tags @> $2::text[]) OR ...)` after the position.
- **What makes check and insert one step.** A conditional append runs at `SERIALIZABLE` and retries a `40001`. The authors chose this over locks because "a store that serialises every writer is `MemoryEventStore` with network latency".
- **Ordering, one line.** `xid8` plus `pg_snapshot_xmin` on the read side.
- **Speed with a large log.** No large-log numbers. Their experiment reports relative throughput at 64 writers: a tag-keyed advisory lock at 0.935 of baseline, the two designs that serialise every writer at 0.062 and 0.033.
- **Concurrent appends with disjoint conditions.** Yes, by SSI. The PostgreSQL GIN README warns: "with fastupdate=on, we effectively always grab a full-index lock, so you could get a lot of false positives" ([GIN README][pg-gin-readme]). Inference: with the default GIN index, two disjoint conditional appends can abort each other.

## Marten (.NET)

Source: [`docs/events/dcb.md`][marten-dcb] at commit `c44cf54`.

- **Tables and tag index.** Two modes. `TagTables` (default): one table for each tag type, `mt_event_tag_<type> (value, seq_id)` with primary key `(value, seq_id)` and a B-tree on `seq_id`. `HStore`: a `tags hstore` column on `mt_events` with one `USING gin (tags)`.
- **Condition statement.** The check does not read the event table. A side table `mt_dcb_tag_version` has one row for each `(tag_table, tag_value, tenant_id)` and, by default, also each (tag value, event type). The read records the versions. The save emits, for each row, a statement that "locks the row and checks it still holds the captured version (`… WHERE version = $captured RETURNING 1`)", and bumps the rows of the tags that its events carry.
- **What makes check and insert one step.** Row locks in one sorted order at `READ COMMITTED`: "no `SERIALIZABLE`, no advisory locks". The version column is not indexed, so a bump can be a HOT update.
- **Speed with a large log.** On 1,000,000 tagged events, PostgreSQL 17: "decision: fetch + append + save, 1 tag" p50 0.89 ms (TagTables) and 0.80 ms (HStore); 16 concurrent writers 5,319 and 5,758 saves per second. Before version 10, `TagTables` answered a query over two tag types "with `LEFT JOIN`s under an `OR`, which reads the whole store: 301 ms at 1M events".
- **Concurrent appends with disjoint conditions.** Yes. Saves over the same tag value take turns. The side table "grows with distinct boundary-tag values, not with event volume".

## Sekiban.Dcb (.NET)

Source: [`PostgresEventStore.cs`][sekiban-store], [`SekibanDcbDbContext.cs`][sekiban-ctx], and [the append benchmark][sekiban-bench] at commit `c3755a7`.

- **Tables and tag index.** `dcb_tags (Id, ServiceId, Tag, TagGroup, EventType, SortableUniqueId, EventId)` with B-trees that include `(ServiceId, Tag, SortableUniqueId)`. A head table `dcb_tag_heads` with primary key `(ServiceId, Tag)` and a `HeadPosition`.
- **Condition statement.** The condition is an expected head position for each tag (`ExpectedTagPosition`), not a query of type and tag. The append locks the head rows with `SELECT ... FROM dcb_tag_heads ... FOR UPDATE` in a fixed order and compares each head with the expected value. For a missing head it reads `MAX("SortableUniqueId") FROM dcb_tags WHERE ServiceId = ... AND Tag = ...`.
- **What makes check and insert one step.** Row locks on the head rows in one transaction.
- **Speed with a large log.** The benchmark varies the number of tags, not the size of the log: about 550 appends per second with one tag and one writer, and about 2,890 per second for 16 writers with five private tags each.
- **Concurrent appends with disjoint conditions.** Yes, when their tags differ.

## AxonIQ PostgreSQL Engine for Axon Framework 5 (Java)

Source: the sources jar [`axoniq-postgresql-5.4.3-sources.jar`][axon-jar] on Maven Central (licensed under the Axoniq Terms of Service), and [the tuning guide][axon-tuning]. The open-source Axon Framework itself has only an aggregate-based JPA engine, which "does not check append criteria" ([event-store-internals.adoc][axon-internals]).

- **Tables and tag index.** `events (global_index INT8 GENERATED BY DEFAULT AS IDENTITY (INCREMENT BY -1), type, ...)`; `tags (global_index, key, value, PRIMARY KEY (key, value, global_index))`; the event type is also written as a tag with the reserved key `__T` by a trigger. `consistency_tags (tag_hash INT4 PRIMARY KEY, global_index INT8)`, at most 2^20 rows, "chosen to accommodate roughly 500 concurrent appends, assuming an average of 3 tags per event, while keeping the hash collision rate below 1%".
- **Condition statement.** A fast step for each append: `INSERT INTO consistency_tags (tag_hash, global_index) SELECT tag_hash, ? FROM unnest(?) AS tag_hash ORDER BY tag_hash ON CONFLICT (tag_hash) DO UPDATE SET global_index = LEAST(...) WHERE (consistency_tags.global_index < ? AND consistency_tags.global_index >= 0) OR consistency_tags.tag_hash <> ALL(?) RETURNING tag_hash`. A hash that is not returned had a later write. Then a precise fallback in a second statement: `... OR NOT EXISTS (SELECT 1 FROM tags t WHERE (t.global_index >= ? OR t.global_index < 0) AND (<condition>) GROUP BY t.global_index HAVING COUNT(DISTINCT (t.key, t.value)) = ? LIMIT 1)`. The fallback is a separate statement because a statement that waits for a row lock "still sees the snapshot from before the wait began" for other tables.
- **What makes check and insert one step.** The upsert locks the `consistency_tags` rows of every tag of the append in ascending order. A condition item with only a type has no row to lock and runs the precise check directly.
- **Ordering, one line.** Events get a negative temporary index, and a finalizer later assigns monotonic positive indexes from `events_monotonic_seq`.
- **Speed with a large log.** No numbers found.
- **Concurrent appends with disjoint conditions.** Yes, unless their tags collide in a hash slot.

## factcast (Java, Not DCB)

Source: [`PgConstants.java`][factcast-const], [`PgQueryBuilder.java`][factcast-query], [`PgFactStore.java`][factcast-store], [`AdvisoryWriteLock.java`][factcast-lock], and [`StoreConfigurationProperties.java`][factcast-props] at commit `1e83018`.

- **Tables and tag index.** Facts have a `header jsonb`. "Tail indexes" are partial GIN indexes, `create index concurrently ... using GIN(header jsonb_path_ops) WITH (...) WHERE ser > <n>`, rebuilt by a schedule; `tailGenerationsToKeep = 3`; `fastupdate` with `gin_pending_list_limit = 4096` by default, and it can be turned off.
- **Condition statement.** `publishIfUnchanged` compares a state token with the last matching serial: `WITH boundary AS MATERIALIZED (SELECT MAX(ser) - 20000 AS cutoff FROM fact) SELECT COALESCE((SELECT ser FROM fact WHERE <spec> AND ser > (SELECT cutoff FROM boundary) ORDER BY ser DESC LIMIT 1), (WITH subq AS MATERIALIZED (SELECT ser FROM fact WHERE <spec>) SELECT MAX(ser) FROM subq), 0)`. The comment states that a backward scan alone "might have a catastrophic runtime" for rare facts, so the scan stops after 20,000 facts and the `MATERIALIZED` CTE then uses the GIN index.
- **What makes check and insert one step.** `pg_advisory_xact_lock(128)`, the same lock that every publication takes.
- **Speed with a large log.** No numbers found.
- **Concurrent appends with disjoint conditions.** No.

## Other Stores, Briefly

- **UmaDB** (Rust, not PostgreSQL): "Only one writer can execute at a time". Tags go into a B+ tree keyed by "a stable 64-bit hash of the tag string", with a subtree for a frequent tag ([architecture][umadb-arch]). The Python `eventsourcing` author built it from the tags-table idea.
- **Emmett** (TypeScript): no DCB or tag selection found at commit `22ee5f4`.
- **Occurrent**: DCB on MongoDB, not PostgreSQL; not read in depth.
- **EventSourcingDB, Genesis DB, Sekiban's Orleans layer, Gember, Backslash, skilj, factos_pog, Boundless**: not read.

## Comparison

| Store | Tag storage | Tag index | Condition check | Check and insert as one step | Disjoint conditions in parallel | Published speed with a large log |
| --- | --- | --- | --- | --- | --- | --- |
| `evan-postgres` | `TEXT[]` | GIN, `fastupdate` on | `NOT EXISTS` with `kind = ANY` and `@>` after position | global advisory lock, `READ COMMITTED` | no | 0.3 s at about 700,000 events (production, sequential scan) |
| Doctrine adapter | `jsonb` | GIN `jsonb_path_ops` | `NOT EXISTS` over a `UNION ALL` / `GROUP BY` derived table | advisory lock per table, `READ COMMITTED` | no | 0.8 ms at 5,000,000 (2 items, after head - 1000) |
| Disintegrate | one column per identifier | B-tree per column | `SELECT EXISTS` then `INSERT` | `SERIALIZABLE` | yes (SSI) | none |
| `eventsourcing` | tags table | B-tree `(tag, id)` | CTE with `GROUP BY ... HAVING` in a function | `LOCK TABLE ... EXCLUSIVE` | no | 100-200 µs at millions (author's statement) |
| sliceworkz | `TEXT[]` | GIN, and `btree_gin` | ordered probe `LIMIT 1 IS NULL`, or `NOT EXISTS` without cursor | advisory lock per stream | across streams only | 44 ms (entity of 17,000) and 1.16 s (cached plan) at 10,000,000 |
| collie | `jsonb` plus tags table | PK `(key, value, sequence_number)` | `EXISTS` with `GROUP BY ... HAVING` | advisory locks per (type, tag), or global | yes in staging mode | rates hold at 100,000,000 |
| Kraken | `TEXT[]` | GIN, `fastupdate=off` | `PERFORM ... LIMIT 1` or `EXISTS` with fixed planner settings | advisory locks per (type, tag) plus intent locks | yes | none |
| go-crablet | `TEXT[]` | GIN | `COUNT(*)` with `@>` | none found (inference) | yes, unsafe (inference) | 100 events only |
| ts-effect-crablet | `TEXT[]` | GIN | `EXISTS` with `@>` | advisory locks per (type, tag) | yes | none |
| happenstance | `TEXT[]` | GIN, `fastupdate` on | same predicate as the read | `SERIALIZABLE` with retry | yes (SSI, false aborts likely) | none |
| Marten | tag tables or `hstore` | PK `(value, seq_id)` or GIN | version compare on `mt_dcb_tag_version` | row locks, `READ COMMITTED` | yes | 0.89 ms decision p50 at 1,000,000 |
| Sekiban | tags table | B-tree `(ServiceId, Tag, SortableUniqueId)` | head compare on `dcb_tag_heads` | row locks `FOR UPDATE` | yes | none for log size |
| AxonIQ | tags table | PK `(key, value, global_index)` | hash-slot upsert, then precise fallback | row locks on `consistency_tags` | yes (except hash collisions) | none |
| factcast | `jsonb` header | partial GIN tail indexes | bounded backward scan, then `MATERIALIZED` CTE | one global advisory lock | no | none |

## What This Means for `evan-postgres`

Facts and options only. The decision belongs to the map.

### The Planner Fault Has Known Fixes Inside the Array/GIN Design

- **Turn off the pending list.** Kraken builds its GIN index with `fastupdate=off`. The cost estimate then has no pending pages at the start of a GIN scan. Each insert then updates the GIN entries at once, which costs more per insert. factcast makes this a setting. This removes one cause, but not the row goal: a bitmap scan still pays its whole index cost before the first row.
- **Hide the row goal.** The Doctrine adapter puts each item in a `UNION ALL` and groups the positions. factcast uses `WITH ... AS MATERIALIZED`. Both make the planner plan the tag scan for all rows. The Doctrine numbers (0.8 ms at 5,000,000 events) come from this shape plus the position inside each criterion.
- **Use the row goal on purpose.** sliceworkz writes the check as `(SELECT position ... ORDER BY position LIMIT 1) IS NULL` when there is a cursor, so the planner walks the position index from the cursor. Its cost grows with the events after the cursor, not with the history of the tag. It fits the guard path, not `append_in_transaction_unless_selected`, which checks from position 0.
- **Plan caching is a second risk.** sliceworkz measured a cached generic plan that scanned the whole table (1.16 s) while a custom plan took 0.06 ms, and it turns off server-side preparation for the check without a cursor. Kraken forces a generic plan with planner settings instead. `sqlx` prepares and caches statements by default, and the text of the `evan-postgres` condition differs only by the number of items. Inference: after five runs of one statement text, PostgreSQL can choose a generic plan that does not see the bound tags.

### A Separate Tags Table With a B-tree

- Five stores use one: `eventsourcing` `(tag, id)`, collie `(key, value, sequence_number)`, AxonIQ `(key, value, global_index)`, Marten `(value, seq_id)` for each tag type, and Sekiban `(ServiceId, Tag, SortableUniqueId)`. In each, the position is the last key column, so `tag = $t AND position > $p` is one B-tree range that starts at the cursor. A B-tree supports plain index scans, so a one-row goal makes this path cheaper, not dearer.
- An item with several tags needs all of them. All five use `GROUP BY position HAVING count(DISTINCT tag) = n` (or the same with key and value).
- The kind needs a place. `eventsourcing` joins the events table through `(id) INCLUDE (type)`. AxonIQ writes the type as a reserved tag `__T`, so the whole check stays in the tags table. Sekiban stores `EventType` on each tag row. collie checks the type with a join to `events`.
- An item with kinds but no tags still needs the `(kind, position)` B-tree of the events table. `eventsourcing` and collie use a `LATERAL ... ORDER BY id LIMIT 1` probe for it.
- The cost moves to the write: one more row for each tag of each event, in the same transaction. The `eventsourcing` author measured the tags table against array/GIN and tsvector/GIN and kept the tags table. Marten states that since version 10 its tag tables and its `hstore`/GIN mode "perform comparably".
- No author publishes a direct comparison of `TEXT[]` with GIN against a tags table at the same log size with the same planner settings. The prototype can produce it.

### Checks That Do Not Grow With the Log

- Marten, Sekiban, and AxonIQ check a row for each tag, so the check costs the same at 1,000 and at 10,000,000 events. Their price: every append must update the row of every tag it carries, also an append without a condition. Marten and AxonIQ also keep a row for each (tag, kind), or fall back to a scan for kinds. An item with only kinds has no row in all three.

### Parallel Appends

- Each store that lets disjoint conditions run in parallel uses one of three tools: advisory locks per (kind, tag) for the condition and for the new events (collie, Kraken, ts-effect-crablet), row locks on a row per tag (Marten, Sekiban, AxonIQ), or `SERIALIZABLE` (Disintegrate, happenstance). The lock keys must include the tags of the new events, or an append without the same condition can slip in. Each store pairs this with a change to log order (a flusher, a read barrier, `xid8`, or a finalizer), which is the subject of the sibling ticket.
- With `SERIALIZABLE`, a GIN index with `fastupdate=on` takes "effectively ... a full-index lock", so false aborts become likely ([GIN README][pg-gin-readme]).

### Suggestions for the Prototype

The prototype question is: "Does a table of tags with a B-tree index make the check of a condition cheap and stable?" The sources suggest these cases:

- Both shapes: the guard (cursor near the head) and `append_in_transaction_unless_selected` (from position 0).
- A tag with no match, a tag with a long history, and an item with two tags.
- An item with kinds and no tags.
- Plans with a full pending list and with an empty one, and a custom plan against a generic plan (`plan_cache_mode`).
- The array/GIN baseline with `fastupdate=off` and with the derived-table shape, so the comparison is against the best array design and not the current one.
- The cost of the extra tag rows on the write.

[axon-internals]: https://github.com/AxonFramework/AxonFramework/blob/bdb105fe8b6bf2290090fc49e9be58259f91b343/docs/reference-guide/modules/events/pages/event-store-internals.adoc
[axon-jar]: https://repo1.maven.org/maven2/io/axoniq/framework/axoniq-postgresql/5.4.3/axoniq-postgresql-5.4.3-sources.jar
[axon-tuning]: https://docs.axoniq.io/axon-framework-reference/5.3/tuning/rdbms-tuning/
[collie-bench]: https://github.com/DenBeke/collie/blob/dc4ce96cdad2d46b9cdc9623cd3ca46a05bbfe71/docs/benchmark.md
[collie-pg]: https://github.com/DenBeke/collie/blob/dc4ce96cdad2d46b9cdc9623cd3ca46a05bbfe71/postgres/postgres.go
[collie-readme]: https://github.com/DenBeke/collie/blob/dc4ce96cdad2d46b9cdc9623cd3ca46a05bbfe71/postgres/README.md
[crablet-append]: https://github.com/rodolfodpk/go-crablet/blob/75cc2d7127e1bcca52bc2815285a6008ad7855b1/pkg/dcb/append.go
[crablet-perf]: https://github.com/rodolfodpk/go-crablet/blob/75cc2d7127e1bcca52bc2815285a6008ad7855b1/docs/performance-local.md
[crablet-schema]: https://github.com/rodolfodpk/go-crablet/blob/75cc2d7127e1bcca52bc2815285a6008ad7855b1/docker-entrypoint-initdb.d/schema.sql
[disintegrate-docs]: https://github.com/disintegrate-es/disintegrate/blob/c62981aec588084e0845d2532e7cd555b8c01328/docs/docs/postgres.md
[disintegrate-migrator]: https://github.com/disintegrate-es/disintegrate/blob/c62981aec588084e0845d2532e7cd555b8c01328/disintegrate-postgres/src/migrator.rs
[disintegrate-query]: https://github.com/disintegrate-es/disintegrate/blob/c62981aec588084e0845d2532e7cd555b8c01328/disintegrate-postgres/src/event_store/query.rs
[disintegrate-store]: https://github.com/disintegrate-es/disintegrate/blob/c62981aec588084e0845d2532e7cd555b8c01328/disintegrate-postgres/src/event_store.rs
[disintegrate-v3]: https://github.com/disintegrate-es/disintegrate/blob/v3.0.0/disintegrate-postgres/src/event_store.rs
[doctrine-decisions]: https://github.com/bwaidelich/dcb-eventstore-doctrine/blob/3ea12ce1aea8c699dddab2c50a47032d53a5d5c2/docs/decisions.md
[doctrine-store]: https://github.com/bwaidelich/dcb-eventstore-doctrine/blob/3ea12ce1aea8c699dddab2c50a47032d53a5d5c2/src/DoctrineEventStore.php
[es-dcb]: https://github.com/pyeventsourcing/eventsourcing/blob/d74f2831597afcb749bec6264a2dd1151571dedd/eventsourcing/postgres/dcb.py
[es-dcb-docs]: https://github.com/pyeventsourcing/eventsourcing/blob/v9.5.9/docs/topics/dcb.rst
[es-speedrun]: https://github.com/pyeventsourcing/eventsourcing/blob/v9.5.9/docs/topics/examples/dcb-enrolment-speedrun.rst
[factcast-const]: https://github.com/factcast/factcast/blob/1e83018d5457743d52d40732b2815a6ede646d5c/factcast-store/src/main/java/org/factcast/store/internal/PgConstants.java
[factcast-lock]: https://github.com/factcast/factcast/blob/1e83018d5457743d52d40732b2815a6ede646d5c/factcast-store/src/main/java/org/factcast/store/internal/lock/AdvisoryWriteLock.java
[factcast-props]: https://github.com/factcast/factcast/blob/1e83018d5457743d52d40732b2815a6ede646d5c/factcast-store/src/main/java/org/factcast/store/StoreConfigurationProperties.java
[factcast-query]: https://github.com/factcast/factcast/blob/1e83018d5457743d52d40732b2815a6ede646d5c/factcast-store/src/main/java/org/factcast/store/internal/query/PgQueryBuilder.java
[factcast-store]: https://github.com/factcast/factcast/blob/1e83018d5457743d52d40732b2815a6ede646d5c/factcast-store/src/main/java/org/factcast/store/internal/PgFactStore.java
[hap-query]: https://github.com/Wet-Ink-Corporation/happenstance/blob/331fef042244fdca6a3dd40b4a9f6f647c51feeb/crates/happenstance-postgres/src/query_sql.rs
[hap-schema]: https://github.com/Wet-Ink-Corporation/happenstance/blob/331fef042244fdca6a3dd40b4a9f6f647c51feeb/crates/happenstance-postgres/migrations/0001_event_log.sql
[hap-store]: https://github.com/Wet-Ink-Corporation/happenstance/blob/331fef042244fdca6a3dd40b4a9f6f647c51feeb/crates/happenstance-postgres/src/event_store.rs
[kraken-design]: https://github.com/kraken-tech/dcb-event-store/blob/dd410be665685e827fe2cca1129cd320961906b8/docs/postgres/design.md
[kraken-install]: https://github.com/kraken-tech/dcb-event-store/blob/dd410be665685e827fe2cca1129cd320961906b8/packages/event-store-postgres/src/eventStore/ensureInstalled.ts
[kraken-locks]: https://github.com/kraken-tech/dcb-event-store/blob/dd410be665685e827fe2cca1129cd320961906b8/packages/event-store-postgres/src/eventStore/advisoryLocks.ts
[marten-dcb]: https://github.com/JasperFx/marten/blob/c44cf543854f4a272e09457aea1cbdd932baf590/docs/events/dcb.md
[pg-costsize]: https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/optimizer/path/costsize.c
[pg-gin-readme]: https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/access/gin/README
[pg-ginutil]: https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/access/gin/ginutil.c
[pg-selfuncs]: https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/utils/adt/selfuncs.c
[pg-subselect]: https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/optimizer/plan/subselect.c
[sekiban-bench]: https://github.com/J-Tech-Japan/Sekiban/blob/c3755a772d6b16acef6d7fc973c8d44f52bf68c3/dcb/tests/Sekiban.Dcb.Postgres.AppendBenchmark/RESULTS.md
[sekiban-ctx]: https://github.com/J-Tech-Japan/Sekiban/blob/c3755a772d6b16acef6d7fc973c8d44f52bf68c3/dcb/src/Sekiban.Dcb.Postgres/SekibanDcbDbContext.cs
[sekiban-store]: https://github.com/J-Tech-Japan/Sekiban/blob/c3755a772d6b16acef6d7fc973c8d44f52bf68c3/dcb/src/Sekiban.Dcb.Postgres/PostgresEventStore.cs
[sw-impl]: https://github.com/sliceworkz/eventstore/blob/1a03d56a563832cd68d0b81b4d4c088b85a7a60f/sliceworkz-eventstore-infra-postgres/src/main/java/org/sliceworkz/eventstore/infra/postgres/PostgresEventStorageImpl.java
[sw-lock-doc]: https://github.com/sliceworkz/eventstore/blob/1a03d56a563832cd68d0b81b4d4c088b85a7a60f/docs/design/append-lock-hold.md
[sw-results]: https://github.com/sliceworkz/eventstore/tree/1a03d56a563832cd68d0b81b4d4c088b85a7a60f/sliceworkz-eventstore-benchmark/results
[sw-schema]: https://github.com/sliceworkz/eventstore/blob/1a03d56a563832cd68d0b81b4d4c088b85a7a60f/sliceworkz-eventstore-infra-postgres/src/main/resources/ensure-schema.sql
[tscrablet-append]: https://github.com/rodolfodpk/ts-effect-crablet/blob/9ffae87eca5c1085305203b8487c8a7c0892912c/packages/db-migrations/sql/V2__crablet_append.sql
[umadb-arch]: https://umadb.io/architecture.html
