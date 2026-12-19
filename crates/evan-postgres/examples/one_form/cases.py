"""TASK for aonyx-ai/evan#103, never merged: writes one file for each case and form

A case is a selection of one or more query items. A form says which condition
each item gets in the read of a selection:

  today   Each item gets `kind = ANY(...) AND tags @> ...`, as the store of
          today writes it. An item without tags binds an empty array.
  one     An item without tags gets `kind = ANY(...)`. Each item with tags
          gets the condition of today, which reads the GIN index.
  design  An item without tags gets `kind = ANY(...)`. An item with one tag
          gets the array form through the table of tags. An item with two or
          more tags gets the condition of today.

Each file prepares one statement and runs it three times under EXPLAIN
ANALYZE with a forced generic plan.
"""
import os
C = "position, id, kind, tags, payload, metadata, recorded_at"
ALL = ["frequent.0", "frequent.1", "frequent.2", "frequent.3", "frequent.4", "frequent.5", "github.workflow_runs_imported", "identity.linked"]
TWO = ["frequent.1", "frequent.2"]
RARE = ["identity.linked"]
T = "evan_event_tags"

def lit(values): return "'{" + ",".join(values) + "}'"

def statement(form, items):
    types, args, parts = [], [], []
    def bind(sql_type, value):
        types.append(sql_type); args.append(value); return f"${len(types)}"
    for kinds, tags in items:
        if not tags and form != "today":
            parts.append(f"kind = ANY({bind('text[]', lit(kinds))})")
        elif len(tags) == 1 and form == "design":
            k = bind("text[]", lit(kinds)); t = bind("text", f"'{tags[0]}'")
            parts.append(f"position = ANY(ARRAY(SELECT t0.position FROM {T} t0 WHERE t0.tag = {t} AND t0.kind = ANY({k})))")
        else:
            k = bind("text[]", lit(kinds)); t = bind("text[]", lit(tags))
            parts.append(f"(kind = ANY({k}) AND tags @> {t})")
    where = "(FALSE" + "".join(f" OR {p}" for p in parts) + ")"
    return f"PREPARE s({', '.join(types)}) AS SELECT {C} FROM evan_events WHERE {where} ORDER BY position;", f"s({', '.join(args)})"

CASES = [
 ("one-account", [(ALL, ["account:42"])], ["today", "design"]),
 ("each-event/rare-kind", [(RARE, ["all"])], ["today", "design"]),
 ("region/rare-kind", [(RARE, ["region:0"])], ["today", "design"]),
 ("region/2-kinds", [(TWO, ["region:2"])], ["today", "design"]),
 ("rare-1tag + rare-1tag", [(ALL, ["account:42"]), (ALL, ["account:43"])], ["today", "design"]),
 ("rare-1tag + rare-2tags", [(ALL, ["account:42"]), (ALL, ["account:43", "region:3"])], ["today", "design"]),
 ("frequent-1tag + rare-2tags", [(TWO, ["all"]), (ALL, ["account:43", "region:3"])], ["today", "design"]),
 ("rare-1tag + frequent-2tags", [(ALL, ["account:42"]), (TWO, ["all", "region:2"])], ["today", "design"]),
 ("no-tags + rare-1tag", [(RARE, []), (ALL, ["account:42"])], ["today", "one", "design"]),
 ("no-tags + rare-1tag + rare-2tags", [(RARE, []), (ALL, ["account:42"]), (ALL, ["account:43", "region:3"])], ["today", "one", "design"]),
]
os.makedirs("cases", exist_ok=True)
RELS = "('evan_events','evan_events_pkey','evan_events_tags_idx','evan_events_kind_position_idx','evan_event_tags','evan_event_tags_pkey')"
STAT = f"SELECT 'REL ' || c.relname || '=' || pg_stat_get_xact_blocks_fetched(c.oid) FROM pg_class c WHERE c.relname IN {RELS} ORDER BY c.relname;"
i = 0
for case, items, forms in CASES:
    for form in forms:
        prep, call = statement(form, items)
        out = ["\\timing off", "SET plan_cache_mode = force_generic_plan;", "SET max_parallel_workers_per_gather = 0;", prep]
        for run in range(3):
            out += [f"\\echo == {case} | {form}", "BEGIN;", STAT.replace("REL ", "PRE "),
                    f"EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE {call};", STAT, "ROLLBACK;"]
        open(f"cases/c{i:02d}.sql", "w").write("\n".join(out) + "\n"); i += 1
print(i, "cases")
