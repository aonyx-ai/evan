-- PROTOTYPE for aonyx-ai/evan#101, never merged: an index of pairs of tags.
--
-- The table holds one row for each two different tags of an event, with the
-- tag that sorts first in `tag_a`. An event with n tags has n * (n - 1) / 2
-- rows. Thus the rows of a pair are the events that have both tags, and a
-- lookup for an item with two tags reads only them.
\timing off
CREATE TABLE evan_event_tag_pairs (
    tag_a TEXT COLLATE "C" NOT NULL,
    tag_b TEXT COLLATE "C" NOT NULL,
    kind TEXT COLLATE "C" NOT NULL,
    position BIGINT NOT NULL,
    PRIMARY KEY (tag_a, tag_b, kind, position)
) WITH (autovacuum_enabled = false);
CREATE FUNCTION evan_record_event_tag_pairs() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO evan_event_tag_pairs (tag_a, tag_b, kind, position)
    SELECT DISTINCT a.tag, b.tag, NEW.kind, NEW.position
    FROM unnest(NEW.tags) AS a(tag), unnest(NEW.tags) AS b(tag) WHERE a.tag < b.tag;
    RETURN NULL;
END;
$$;
