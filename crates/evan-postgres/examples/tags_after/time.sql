-- PROTOTYPE for aonyx-ai/evan#101, never merged: measures the time of one
-- call of `evan_merge`. Run it in a copy of the state st3.
--
-- `evan_merge` builds its statement for the count of the kinds and of the
-- tags, so PostgreSQL plans the statement on each call. `evan_merge_static`
-- has a fixed statement for eight kinds and two tags, so PL/pgSQL keeps its
-- plan. On 2026-12-18, 2,000 calls with a place 100 events before the end of
-- the log took 1,042 ms with `evan_merge` and 87 ms with `evan_merge_static`.
-- Thus the plan takes about 0.5 ms of a call, and the read takes about
-- 0.04 ms. For the tags `region:2` and `region:3` from the start of the log,
-- 20 calls took 133 ms and 121 ms.
CREATE FUNCTION evan_merge_static(kinds text[], tags text[], place bigint) RETURNS bigint
LANGUAGE plpgsql STABLE
SET enable_nestloop = off SET enable_hashjoin = off SET enable_sort = off
SET enable_bitmapscan = off SET enable_seqscan = off SET plan_cache_mode = force_generic_plan AS $$
DECLARE found bigint;
BEGIN
    SELECT s1.position INTO found FROM (
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[1] AND t.kind = kinds[1] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[1] AND t.kind = kinds[2] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[1] AND t.kind = kinds[3] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[1] AND t.kind = kinds[4] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[1] AND t.kind = kinds[5] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[1] AND t.kind = kinds[6] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[1] AND t.kind = kinds[7] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[1] AND t.kind = kinds[8] AND t.position > place ORDER BY t.position)) s1
    JOIN (
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[2] AND t.kind = kinds[1] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[2] AND t.kind = kinds[2] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[2] AND t.kind = kinds[3] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[2] AND t.kind = kinds[4] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[2] AND t.kind = kinds[5] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[2] AND t.kind = kinds[6] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[2] AND t.kind = kinds[7] AND t.position > place ORDER BY t.position) UNION ALL
        (SELECT t.position FROM evan_event_tags t WHERE t.tag = tags[2] AND t.kind = kinds[8] AND t.position > place ORDER BY t.position)) s2
    ON s2.position = s1.position ORDER BY s1.position LIMIT 1;
    RETURN found;
END $$;
\set kinds '''{frequent.0,frequent.1,frequent.2,frequent.3,frequent.4,frequent.5,github.workflow_runs_imported,identity.linked}'''
\timing on
SELECT count(evan_merge(:kinds, '{account:42,all}', 499900 + g % 2)) FROM generate_series(1, 2000) g;
SELECT count(evan_merge_static(:kinds, '{account:42,all}', 499900 + g % 2)) FROM generate_series(1, 2000) g;
SELECT count(evan_merge(:kinds, '{region:2,region:3}', g % 2)) FROM generate_series(1, 20) g;
SELECT count(evan_merge_static(:kinds, '{region:2,region:3}', g % 2)) FROM generate_series(1, 20) g;
