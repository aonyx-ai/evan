ALTER TABLE evan_events ADD COLUMN IF NOT EXISTS recorded_at TIMESTAMPTZ;

ALTER TABLE evan_events ALTER COLUMN recorded_at SET DEFAULT clock_timestamp();
