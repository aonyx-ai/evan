CREATE FUNCTION evan_record_position_in_flight() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    drawn BIGINT;
BEGIN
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

CREATE TRIGGER evan_events_record_position_in_flight
BEFORE INSERT ON evan_events
FOR EACH STATEMENT EXECUTE FUNCTION evan_record_position_in_flight();

CREATE FUNCTION evan_watermark() RETURNS BIGINT
LANGUAGE plpgsql VOLATILE AS $$
DECLARE
    drawn BIGINT;
    in_flight BIGINT;
BEGIN
    SELECT CASE WHEN is_called THEN last_value ELSE last_value - 1 END
    INTO drawn
    FROM evan_events_position_seq;

    SELECT MIN(objid::BIGINT)
    INTO in_flight
    FROM pg_locks
    WHERE locktype = 'advisory'
      AND classid = 1702257006
      AND objsubid = 2
      AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
      AND pid <> pg_backend_pid();

    RETURN LEAST(drawn, COALESCE(in_flight, drawn));
END;
$$;
