-- PROTOTYPE for aonyx-ai/evan#101, never merged: the time that the triggers
-- add to an insert, with and without the table of pairs.
--
-- Run it in a copy of st3 with pairs.sql loaded and without the trigger of
-- the pairs. Each statement inserts 20,000 events with 2, 3, 5, or 10 tags
-- in one transaction, first with the trigger of the table of tags only, and
-- then with both triggers. One statement and one commit hide the round trips
-- and the flush of the WAL of an append, so the difference is only the work
-- of the triggers.
--
--   docker exec evan-read-101 psql -U postgres -c "CREATE DATABASE w_append TEMPLATE st3 STRATEGY FILE_COPY"
--   docker exec evan-read-101 psql -U postgres -d w_append -f /pairs.sql -f /append.sql
\timing off
CREATE FUNCTION add_events(count int, tags int) RETURNS void LANGUAGE sql AS $$
INSERT INTO evan_events (id, kind, tags, payload)
SELECT gen_random_uuid(), 'frequent.' || (n % 6),
       ARRAY(SELECT 't' || i || ':' || (n % (10 * i * i + 7)) FROM generate_series(1, tags) AS i),
       decode(repeat(md5(n::text), 16), 'hex')
FROM generate_series(1, count) AS n;
$$;
SELECT add_events(2000, 3);
\echo == tags only
\timing on
SELECT add_events(20000, 2);
SELECT add_events(20000, 2);
SELECT add_events(20000, 3);
SELECT add_events(20000, 3);
SELECT add_events(20000, 5);
SELECT add_events(20000, 5);
SELECT add_events(20000, 10);
SELECT add_events(20000, 10);
\timing off
CREATE TRIGGER evan_events_record_tag_pairs AFTER INSERT ON evan_events FOR EACH ROW EXECUTE FUNCTION evan_record_event_tag_pairs();
SELECT add_events(2000, 3);
\echo == tags and pairs
\timing on
SELECT add_events(20000, 2);
SELECT add_events(20000, 2);
SELECT add_events(20000, 3);
SELECT add_events(20000, 3);
SELECT add_events(20000, 5);
SELECT add_events(20000, 5);
SELECT add_events(20000, 10);
SELECT add_events(20000, 10);
\timing off
SELECT (SELECT count(*) FROM evan_event_tags) AS tag_rows, (SELECT count(*) FROM evan_event_tag_pairs) AS pair_rows;
