CREATE TABLE evan_event_tags (
    tag TEXT COLLATE "C" NOT NULL,
    kind TEXT COLLATE "C" NOT NULL,
    position BIGINT NOT NULL,
    PRIMARY KEY (tag, kind, position)
) WITH (autovacuum_enabled = false);
