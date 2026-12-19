CREATE FUNCTION evan_record_event_tags() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO evan_event_tags (tag, kind, position)
    SELECT DISTINCT tag, NEW.kind, NEW.position FROM unnest(NEW.tags) AS tag;
    RETURN NULL;
END;
$$;
CREATE TRIGGER evan_events_record_tags AFTER INSERT ON evan_events
FOR EACH ROW EXECUTE FUNCTION evan_record_event_tags();
