CREATE TABLE evan_events (
    position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    id UUID NOT NULL CONSTRAINT evan_events_id_key UNIQUE,
    kind TEXT COLLATE "C" NOT NULL,
    tags TEXT[] COLLATE "C" NOT NULL,
    payload BYTEA NOT NULL
);

CREATE INDEX evan_events_kind_position_idx ON evan_events (kind, position);

CREATE INDEX evan_events_tags_idx ON evan_events USING GIN (tags);

CREATE TABLE evan_subscriptions (
    name TEXT COLLATE "C" PRIMARY KEY,
    position BIGINT NOT NULL
);
