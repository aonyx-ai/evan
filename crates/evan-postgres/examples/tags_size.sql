-- PROTOTYPE for aonyx-ai/evan#83. Run with psql on a copy of
-- evan_plan_gin_template or evan_plan_tags_template: the size of each index
-- and table after a VACUUM.
SELECT count(*) AS events FROM evan_events;
VACUUM ANALYZE;
CREATE TABLE tk (tag TEXT COLLATE "C" NOT NULL, kind TEXT COLLATE "C" NOT NULL, position BIGINT NOT NULL, PRIMARY KEY (tag, kind, position));
DO $$ BEGIN IF to_regclass('evan_event_tags') IS NOT NULL THEN INSERT INTO tk SELECT t.tag, e.kind, t.position FROM evan_event_tags t JOIN evan_events e USING (position); END IF; END $$;
VACUUM ANALYZE tk;
SELECT c.relname, pg_size_pretty(pg_relation_size(c.oid)) AS size, pg_relation_size(c.oid)/8192 AS pages FROM pg_class c WHERE relname IN ('evan_events','evan_events_tags_idx','evan_event_tags','evan_event_tags_pkey','tk','tk_pkey','evan_events_pkey','evan_events_kind_position_idx') ORDER BY 1;
