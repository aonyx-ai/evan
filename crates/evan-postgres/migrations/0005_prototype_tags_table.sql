-- PROTOTYPE for aonyx-ai/evan#83, never merged. A table of tags with a
-- B-tree on (tag, position) replaces the GIN index on evan_events.tags.
-- The array stays on evan_events, so that a read returns the tags of an
-- event without a join. A trigger writes the rows of each new event, so
-- that each path that inserts an event fills the table.

CREATE TABLE evan_event_tags (
    tag TEXT COLLATE "C" NOT NULL,
    position BIGINT NOT NULL,
    PRIMARY KEY (tag, position)
);

INSERT INTO evan_event_tags (tag, position)
SELECT DISTINCT tag, position
FROM evan_events, unnest(tags) AS tag;

CREATE FUNCTION evan_record_event_tags() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO evan_event_tags (tag, position)
    SELECT DISTINCT tag, NEW.position FROM unnest(NEW.tags) AS tag;
    RETURN NULL;
END;
$$;

CREATE TRIGGER evan_events_record_tags
AFTER INSERT ON evan_events
FOR EACH ROW EXECUTE FUNCTION evan_record_event_tags();

DROP INDEX evan_events_tags_idx;
