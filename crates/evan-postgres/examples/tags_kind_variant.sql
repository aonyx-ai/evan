-- PROTOTYPE for aonyx-ai/evan#83. Run with psql on the database evan_plan_tags
-- after tags_plan.rs: compares the check through the table of tags with a
-- table that also holds the kind, with a B-tree on (tag, kind, position).
\timing off
SELECT max(position) AS top FROM evan_events \gset
SELECT :top - 100000 AS p100k, :top - 10000 AS p10k \gset
CREATE TABLE tk (tag TEXT COLLATE "C" NOT NULL, kind TEXT COLLATE "C" NOT NULL, position BIGINT NOT NULL, PRIMARY KEY (tag, kind, position));
INSERT INTO tk SELECT t.tag, e.kind, t.position FROM evan_event_tags t JOIN evan_events e USING (position);
VACUUM ANALYZE tk;
VACUUM ANALYZE evan_event_tags;
SET plan_cache_mode = force_generic_plan;
PREPARE every_a(text, text[], bigint) AS SELECT EXISTS (SELECT t0.position FROM evan_event_tags t0 JOIN evan_events e ON e.position = t0.position WHERE t0.tag = $1 AND t0.position > $3 AND e.kind = ANY($2));
PREPARE every_b(text, text[], bigint) AS SELECT EXISTS (SELECT position FROM tk WHERE tag = $1 AND kind = ANY($2) AND position > $3);
PREPARE two_b(text, text, text[], bigint) AS SELECT EXISTS (SELECT t0.position FROM tk t0 JOIN tk t1 ON t1.position = t0.position AND t1.tag = $2 AND t1.kind = t0.kind WHERE t0.tag = $1 AND t0.kind = ANY($3) AND t0.position > $4);
\echo == every-event, 100k after, tags table without kind (vacuumed)
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE every_a('all', '{kind.0,kind.1}', :p100k);
\echo == every-event, 100k after, tags table with kind
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE every_b('all', '{kind.0,kind.1}', :p100k);
\echo == no-match, 100k after, tags table with kind
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE every_b('account:none', '{kind.0,kind.1}', :p100k);
\echo == two-tags, 100k after, tags table with kind
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE two_b('account:42', 'region:2', '{kind.0,kind.1}', :p100k);
\echo == every-event select read from 0, with kind
EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) SELECT e.* FROM evan_events e WHERE position IN (SELECT position FROM tk WHERE tag = 'all' AND kind = ANY('{kind.0,kind.1}') AND position > 0) ORDER BY position;
\echo == sizes
SELECT relname, pg_size_pretty(pg_total_relation_size(oid)) total, pg_size_pretty(pg_relation_size(oid)) heap FROM pg_class WHERE relname IN ('evan_events','evan_event_tags','evan_event_tags_pkey','tk','tk_pkey','evan_events_pkey','evan_events_kind_position_idx');
DROP TABLE tk;
