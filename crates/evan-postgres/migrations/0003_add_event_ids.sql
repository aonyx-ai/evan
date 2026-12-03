ALTER TABLE evan_events ADD COLUMN id UUID NOT NULL DEFAULT gen_random_uuid();
ALTER TABLE evan_events ALTER COLUMN id DROP DEFAULT;
ALTER TABLE evan_events ADD CONSTRAINT evan_events_id_key UNIQUE (id);
