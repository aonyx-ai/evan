CREATE TABLE evan_events (
    position BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    id UUID NOT NULL CONSTRAINT evan_events_id_key UNIQUE,
    kind TEXT NOT NULL,
    payload BYTEA NOT NULL
);

CREATE TABLE evan_subscriptions (
    name TEXT PRIMARY KEY,
    position BIGINT NOT NULL
);
