\timing off
CREATE TABLE evan_events (
    position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    id UUID NOT NULL CONSTRAINT evan_events_id_key UNIQUE,
    kind TEXT COLLATE "C" NOT NULL,
    tags TEXT[] COLLATE "C" NOT NULL,
    payload BYTEA NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    metadata BYTEA NOT NULL DEFAULT ''
) WITH (autovacuum_enabled = false);
CREATE INDEX evan_events_kind_position_idx ON evan_events (kind, position);
CREATE INDEX evan_events_tags_idx ON evan_events USING GIN (tags);
CREATE FUNCTION fill(lo int, hi int) RETURNS void LANGUAGE sql AS $$
INSERT INTO evan_events (id, kind, tags, payload)
SELECT gen_random_uuid(),
       CASE WHEN n IN (10, 20) THEN 'identity.linked'
            WHEN n % 3 = 0 AND n <= 300000 THEN 'github.workflow_runs_imported'
            ELSE 'frequent.' || (n % 6) END,
       ARRAY['account:' || (n % 10000), 'region:' || (n % 20), 'all', 'group:' || (n % 100), 'band:' || (n % 101)]
           || CASE WHEN n % 5000 = 42 THEN ARRAY['team:1'] ELSE ARRAY[]::text[] END,
       decode(repeat(md5(n::text), 16), 'hex')
FROM generate_series(lo, hi) AS n ORDER BY n;
$$;
