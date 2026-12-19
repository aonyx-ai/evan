"""TASK for aonyx-ai/evan#103, never merged: writes the cases that measure the time of a selection with two items

A selection with two items that have tags gets a `BitmapOr` in the forms
with an array. PostgreSQL then examines the whole condition again for each
row, and it searches an array from a subquery element by element. The cases
use the second log, where a tag has 50, 5,000, 25,000, or 500,000 events.

  today      Each item gets `kind = ANY(...) AND tags @> ...`.
  design     An item with one tag gets an array of its own through the table
             of tags. An item with two or more tags gets the condition of
             today.
  one-array  The positions of all items go into one array. An item with one
             tag gives its positions from the table of tags. An item with two
             or more tags gives its positions from `evan_events` with the
             condition of today. An item without tags gives its positions
             from `evan_events` with `kind = ANY(...)`.

In the form `design`, an item without tags gets `kind = ANY(...)`. In the
form `today`, it binds an empty array of tags.
"""
import os
C = "position, id, kind, tags, payload, metadata, recorded_at"
ALL = ["frequent.0", "frequent.1", "frequent.2", "frequent.3", "frequent.4", "frequent.5", "github.workflow_runs_imported", "identity.linked"]
TWO = ["frequent.1", "frequent.2"]
T = "evan_event_tags"

def lit(values): return "'{" + ",".join(values) + "}'"

def statement(form, items):
    types, args, parts, subs = [], [], [], []
    def bind(sql_type, value):
        types.append(sql_type); args.append(value); return f"${len(types)}"
    for kinds, tags in items:
        if not tags and form != "today":
            k = bind("text[]", lit(kinds))
            subs.append(f"SELECT e.position FROM evan_events e WHERE e.kind = ANY({k})")
            parts.append(f"kind = ANY({k})")
        elif len(tags) == 1 and form != "today":
            k = bind("text[]", lit(kinds)); t = bind("text", f"'{tags[0]}'")
            sub = f"SELECT t0.position FROM {T} t0 WHERE t0.tag = {t} AND t0.kind = ANY({k})"
            subs.append(sub); parts.append(f"position = ANY(ARRAY({sub}))")
        else:
            k = bind("text[]", lit(kinds)); t = bind("text[]", lit(tags))
            subs.append(f"SELECT e.position FROM evan_events e WHERE e.kind = ANY({k}) AND e.tags @> {t}")
            parts.append(f"(kind = ANY({k}) AND tags @> {t})")
    if form == "one-array":
        where = "position = ANY(ARRAY(" + " UNION ALL ".join(subs) + "))"
    else:
        where = "(FALSE" + "".join(f" OR {p}" for p in parts) + ")"
    return f"PREPARE s({', '.join(types)}) AS SELECT {C} FROM evan_events WHERE {where} ORDER BY position;", f"s({', '.join(args)})"

RARE = ["identity.linked"]
RARE2 = (ALL, ["account:43", "region:3"])
F = ["today", "design", "one-array"]
CASES = [
 ("1 tag of 50 + 2 tags of 50", [(ALL, ["account:42"]), RARE2], F),
 ("1 tag of 5,000 + 2 tags of 50", [(ALL, ["group:7"]), RARE2], F),
 ("1 tag of 25,000 + 2 tags of 50", [(ALL, ["region:2"]), RARE2], F),
 ("1 tag of 166,667 + 2 tags of 50", [(TWO, ["all"]), RARE2], F),
 ("1 tag of 50 + 1 tag of 50", [(ALL, ["account:42"]), (ALL, ["account:43"])], F),
 ("1 tag of 5,000 + 1 tag of 5,000", [(ALL, ["group:7"]), (ALL, ["group:9"])], F),
 ("1 tag of 25,000 + 1 tag of 25,000", [(ALL, ["region:2"]), (ALL, ["region:3"])], F),
 ("1 tag of 166,667 + 1 tag of 25,000", [(TWO, ["all"]), (ALL, ["region:2"])], F),
 ("no tags, 2 events + 1 tag of 50", [(RARE, []), (ALL, ["account:42"])], F),
 ("no tags, 2 events + 1 tag of 5,000", [(RARE, []), (ALL, ["group:7"])], F),
 ("no tags, 2 events + 1 tag of 25,000", [(RARE, []), (ALL, ["region:2"])], F),
 ("no tags, 166,667 events + 1 tag of 5,000", [(TWO, []), (ALL, ["group:7"])], F),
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
