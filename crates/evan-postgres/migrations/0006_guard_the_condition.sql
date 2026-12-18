-- PROTOTYPE, never merged. The guards of the ticket aonyx-ai/evan#91.
--
-- The one row of `evan_guard` selects the guard of the condition:
--
--   log     a conditional append takes the lock of the log, and an append
--           without a condition takes no lock (the reader prototype)
--   shared  each insert takes the lock of the log in shared mode, and a
--           conditional append takes it in exclusive mode first
--   tags    each insert takes a shared lock for its kind and for each of its
--           tags, and a conditional append takes the locks of its query in
--           exclusive mode first
CREATE TABLE evan_guard (
    one_row BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK (one_row),
    mode TEXT NOT NULL CHECK (mode IN ('log', 'shared', 'tags'))
);

INSERT INTO evan_guard (mode) VALUES ('log');

CREATE FUNCTION evan_tag_key(tag TEXT) RETURNS BIGINT
LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended('evan:tag:' || tag, 0) $$;

CREATE FUNCTION evan_kind_key(kind TEXT) RETURNS BIGINT
LANGUAGE sql IMMUTABLE AS $$ SELECT hashtextextended('evan:kind:' || kind, 0) $$;

-- The statement trigger of the reader prototype, with the shared lock of the
-- log before it records the position. An insert that waits for the lock has
-- then no record, so it does not hold the watermark back.
CREATE OR REPLACE FUNCTION evan_record_position_in_flight() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    drawn BIGINT;
BEGIN
    IF (SELECT mode FROM evan_guard) = 'shared' THEN
        PERFORM pg_advisory_xact_lock_shared(1702257006::BIGINT);
    END IF;

    IF current_setting('evan.in_flight', true) = 'on' THEN
        RETURN NULL;
    END IF;

    SELECT CASE WHEN is_called THEN last_value ELSE last_value - 1 END
    INTO drawn
    FROM evan_events_position_seq;

    PERFORM pg_advisory_xact_lock_shared(1702257006, drawn::INT);
    PERFORM set_config('evan.in_flight', 'on', true);

    RETURN NULL;
END;
$$;

-- The row trigger of the guard `tags`. PostgreSQL draws the position of a
-- row before this trigger runs. An insert that waited for a lock would keep
-- a position that is lower than the position of the conditional append that
-- it waited for. Thus the trigger draws a new position after the locks.
CREATE FUNCTION evan_lock_tags_of_event() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    key BIGINT;
BEGIN
    IF (SELECT mode FROM evan_guard) <> 'tags' THEN
        RETURN NEW;
    END IF;

    FOR key IN
        SELECT DISTINCT keys.key
        FROM (
            SELECT evan_tag_key(tag) AS key FROM unnest(NEW.tags) AS tag
            UNION ALL
            SELECT evan_kind_key(NEW.kind)
        ) AS keys
        ORDER BY keys.key
    LOOP
        PERFORM pg_advisory_xact_lock_shared(key);
    END LOOP;

    NEW.position := nextval('evan_events_position_seq');

    RETURN NEW;
END;
$$;

CREATE TRIGGER evan_events_lock_tags_of_event
BEFORE INSERT ON evan_events
FOR EACH ROW EXECUTE FUNCTION evan_lock_tags_of_event();

-- Takes the locks of a conditional append of the guard `tags`, in the order
-- of their keys. A key of the query gets an exclusive lock, and a key that
-- only the event has gets a shared lock.
CREATE FUNCTION evan_lock_condition(
    query_tags TEXT[],
    query_kinds TEXT[],
    event_tags TEXT[],
    event_kind TEXT
) RETURNS VOID
LANGUAGE plpgsql AS $$
DECLARE
    lock RECORD;
BEGIN
    FOR lock IN
        SELECT keys.key, bool_or(keys.exclusive) AS exclusive
        FROM (
            SELECT evan_tag_key(tag) AS key, TRUE AS exclusive FROM unnest(query_tags) AS tag
            UNION ALL
            SELECT evan_kind_key(kind), TRUE FROM unnest(query_kinds) AS kind
            UNION ALL
            SELECT evan_tag_key(tag), FALSE FROM unnest(event_tags) AS tag
            UNION ALL
            SELECT evan_kind_key(event_kind), FALSE
        ) AS keys
        GROUP BY keys.key
        ORDER BY keys.key
    LOOP
        IF lock.exclusive THEN
            PERFORM pg_advisory_xact_lock(lock.key);
        ELSE
            PERFORM pg_advisory_xact_lock_shared(lock.key);
        END IF;
    END LOOP;
END;
$$;
