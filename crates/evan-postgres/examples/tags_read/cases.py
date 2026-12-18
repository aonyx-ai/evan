"""TASK for aonyx-ai/evan#94, never merged: writes one file for each case and form

Each file prepares one statement and runs it three times under EXPLAIN
ANALYZE with a forced generic plan. Run it in this directory before states.sh.
"""
import os
C = "position, id, kind, tags, payload, metadata, recorded_at"
ALL = "'{frequent.0,frequent.1,frequent.2,frequent.3,frequent.4,frequent.5,github.workflow_runs_imported,identity.linked}'"
TWO = "'{frequent.1,frequent.2}'"
T = "evan_event_tags"
PREP = {
 "today": f"PREPARE s(text[], text[]) AS SELECT {C} FROM evan_events WHERE (FALSE OR (kind = ANY($1) AND tags @> $2)) ORDER BY position;",
 "array": f"PREPARE s(text[], text) AS SELECT {C} FROM evan_events WHERE (FALSE OR position = ANY(ARRAY(SELECT t0.position FROM {T} t0 WHERE t0.tag = $2 AND t0.kind = ANY($1)))) ORDER BY position;",
 "ordered": f"PREPARE s(text[], text) AS SELECT {C} FROM evan_events WHERE (FALSE OR position = ANY(ARRAY(SELECT t0.position FROM {T} t0 WHERE t0.tag = $2 AND t0.kind = ANY($1) ORDER BY t0.tag, t0.kind, t0.position))) ORDER BY position;",
 "rarest": f"PREPARE s(text[], text[]) AS SELECT {C} FROM evan_events WHERE (FALSE OR (position = ANY(ARRAY(SELECT t0.position FROM {T} t0 WHERE t0.tag = (SELECT c.tag FROM unnest($2) AS c(tag) ORDER BY (SELECT count(*) FROM (SELECT 1 FROM {T} p WHERE p.tag = c.tag LIMIT 1000) n), c.tag LIMIT 1) AND t0.kind = ANY($1))) AND tags @> $2)) ORDER BY position;",
 "join": f"PREPARE s(text[], text, text) AS SELECT {C} FROM evan_events WHERE (FALSE OR position = ANY(ARRAY(SELECT t0.position FROM {T} t0 JOIN {T} t1 ON t1.tag = $3 AND t1.kind = t0.kind AND t1.position = t0.position WHERE t0.tag = $2 AND t0.kind = ANY($1)))) ORDER BY position;",
 "filter": f"PREPARE s(text[], text, text[]) AS SELECT {C} FROM evan_events WHERE (FALSE OR (position = ANY(ARRAY(SELECT t0.position FROM {T} t0 WHERE t0.tag = $2 AND t0.kind = ANY($1))) AND tags @> $3)) ORDER BY position;",
}
CASES = [
 ("each-event/2-kinds", "today", f"s({TWO}, '{{all}}')"),
 ("each-event/2-kinds", "array", f"s({TWO}, 'all')"),
 ("each-event/all-kinds", "today", f"s({ALL}, '{{all}}')"),
 ("each-event/all-kinds", "array", f"s({ALL}, 'all')"),
 ("one-account", "today", f"s({ALL}, '{{account:42}}')"),
 ("one-account", "array", f"s({ALL}, 'account:42')"),
 ("no-event", "today", f"s({ALL}, '{{account:none}}')"),
 ("no-event", "array", f"s({ALL}, 'account:none')"),
 ("each-event/2-kinds", "ordered", f"s({TWO}, 'all')"),
 ("each-event/all-kinds", "ordered", f"s({ALL}, 'all')"),
 ("one-account", "ordered", f"s({ALL}, 'account:42')"),
 ("all+region", "today", f"s({TWO}, '{{all,region:2}}')"),
 ("all+region", "join", f"s({TWO}, 'all', 'region:2')"),
 ("region+all", "join", f"s({TWO}, 'region:2', 'all')"),
 ("all+region", "filter", f"s({TWO}, 'all', '{{region:2}}')"),
 ("region+all", "filter", f"s({TWO}, 'region:2', '{{all}}')"),
 ("all+account", "today", f"s({ALL}, '{{all,account:42}}')"),
 ("all+account", "join", f"s({ALL}, 'all', 'account:42')"),
 ("account+all", "join", f"s({ALL}, 'account:42', 'all')"),
 ("all+account", "filter", f"s({ALL}, 'all', '{{account:42}}')"),
 ("account+all", "filter", f"s({ALL}, 'account:42', '{{all}}')"),
 ("all+account", "rarest", f"s({ALL}, '{{all,account:42}}')"),
 ("account+all", "rarest", f"s({ALL}, '{{account:42,all}}')"),
 ("all+region", "rarest", f"s({TWO}, '{{all,region:2}}')"),
 ("one-account", "rarest", f"s({ALL}, '{{account:42}}')"),
 ("each-event/2-kinds", "rarest", f"s({TWO}, '{{all}}')"),
]
os.makedirs("cases", exist_ok=True)
RELS = "('evan_events','evan_events_pkey','evan_events_tags_idx','evan_events_kind_position_idx','evan_event_tags','evan_event_tags_pkey')"
STAT = f"SELECT 'REL ' || c.relname || '=' || pg_stat_get_xact_blocks_fetched(c.oid) FROM pg_class c WHERE c.relname IN {RELS} ORDER BY c.relname;"
for i, (case, form, call) in enumerate(CASES):
    out = ["\\timing off", "SET plan_cache_mode = force_generic_plan;", "SET max_parallel_workers_per_gather = 0;", PREP[form]]
    for run in range(3):
        out += [f"\\echo == {case} | {form}", "BEGIN;", STAT.replace("REL ", "PRE "),
                f"EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE {call};", STAT, "ROLLBACK;"]
    open(f"cases/c{i:02d}.sql", "w").write("\n".join(out) + "\n")
