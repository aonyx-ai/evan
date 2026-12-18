"""PROTOTYPE for aonyx-ai/evan#101, never merged: writes one file for each case and form

A case is one statement of the store for a query item with two or more tags
and a place: the lookup of a transactional subscription, which returns the
first event of the item after the place, or the check of an append, which
tells if the log holds an event of the item after the place. Each file
prepares the statement, runs it three times under EXPLAIN ANALYZE with a
forced generic plan, and then prints its answer. Run it in this directory
before drive.sh.

Before the three runs, a form with a function calls its function with tags
that no event has. The call reads the catalog and compiles the function, and
it reads no row of a tag. Thus the first run gives the pages of the first
read in a fresh state. In a state without a vacuum, the first read of a page
of the table of tags marks the page as all-visible, so the second run reads
fewer pages.

The forms:

  today     the condition of today, `kind = ANY(...) AND tags @> ...`, with
            a walk of the primary key from the place
  ranged    rarest tag first, as aonyx-ai/evan#99 measured it: a count of at
            most 1,000 rows of each tag selects the tag, and the lookup finds
            the first event of each kind apart
  walk      `evan_walk` of forms.sql: one walk of the rarest tag in the order
            of the positions, with settings that leave the planner no sort
  step      `evan_step` of forms.sql: a step from tag to tag, as a loop
  step-sql  the same step as one statement with a recursive query, which
            needs no function
  merge     `evan_merge` of forms.sql: a merge join of one walk for each tag
            over all kinds, with settings that leave the planner only this plan
  merge-kind  `evan_merge_kind` of forms.sql: the same merge join for each
            kind apart
  gin       each event of the item from the GIN index, and then the first
            after the place
  merge-free  the statement of `merge` as a part of the statement of the
            store, without a function and thus without the settings. It runs
            as a set of cases of its own, with the prefixes `x` and `y`.

The GIN index stays in each case, because aonyx-ai/evan#99 kept it in the
design.
"""
import os, sys
C = "position, id, kind, tags, payload, metadata, recorded_at"
ALL = "'{frequent.0,frequent.1,frequent.2,frequent.3,frequent.4,frequent.5,github.workflow_runs_imported,identity.linked}'"
T = "evan_event_tags"
COUNT = f"SELECT 1 FROM {T} p WHERE p.tag >= c.tag AND p.tag <= c.tag ORDER BY p.tag, p.kind, p.position LIMIT 1000"
PICK = f"(SELECT c.tag FROM unnest($2) AS c(tag) ORDER BY (SELECT count(*) FROM ({COUNT}) n), c.tag LIMIT 1)"
MATCHES = "(SELECT e.tags @> $2 FROM evan_events e WHERE e.position = t0.position)"
ITEM = "(FALSE OR (kind = ANY($1) AND tags @> $2))"
GIN = f"(SELECT position FROM evan_events WHERE kind = ANY($1) AND tags @> $2 OFFSET 0) g"
STEP = f"""WITH RECURSIVE s(c, i, agreed) AS (
  SELECT $3 + 1, 0, 0
  UNION ALL
  SELECT n.p, s.i + 1, CASE WHEN n.p = s.c THEN s.agreed + 1 ELSE 1 END
  FROM s CROSS JOIN LATERAL (SELECT min(y.p) AS p FROM unnest($1) AS k(kind), LATERAL (
      SELECT x.position AS p FROM {T} x WHERE x.tag = ($2)[s.i % cardinality($2) + 1] AND x.kind = k.kind AND x.position >= s.c
      ORDER BY x.position LIMIT 1) y) n
  WHERE s.agreed < cardinality($2) AND n.p IS NOT NULL)"""
FIRST = {
 "walk": "(SELECT evan_walk($1, $2, $3))",
 "step": "(SELECT evan_step($1, $2, $3))",
 "merge": "(SELECT evan_merge($1, $2, $3))",
 "merge-kind": "(SELECT evan_merge_kind($1, $2, $3, false))",
 "step-sql": f"({STEP} SELECT c FROM s WHERE agreed >= cardinality($2))",
 "gin": f"(SELECT min(g.position) FROM {GIN} WHERE g.position > $3)",
}
EXISTS = {
 "walk": "SELECT evan_walk($1, $2, $3) IS NOT NULL",
 "step": "SELECT evan_step($1, $2, $3) IS NOT NULL",
 "merge": "SELECT evan_merge($1, $2, $3) IS NOT NULL",
 "merge-kind": "SELECT evan_merge_kind($1, $2, $3, true) IS NOT NULL",
 "step-sql": f"SELECT EXISTS ({STEP} SELECT 1 FROM s WHERE agreed >= cardinality($2))",
 "gin": f"SELECT EXISTS (SELECT 1 FROM {GIN} WHERE g.position > $3)",
}

def free(count):
    """The statement of `evan_merge` for eight kinds and a count of tags, as text"""
    def walks(i): return " UNION ALL ".join(f"(SELECT t.position FROM {T} t WHERE t.tag = ($2)[{i}] AND t.kind = ($1)[{j}] AND t.position > $3 ORDER BY t.position)" for j in range(1, 9))
    joins = " JOIN ".join(f"({walks(i)}) s{i}" + (f" ON s{i}.position = s1.position" if i > 1 else "") for i in range(1, count + 1))
    return f"SELECT s1.position FROM {joins} ORDER BY s1.position LIMIT 1"

def lookup(form):
    """The lookup of a transactional subscription: the first event of the item after a place"""
    if form == "today":
        return f"SELECT {C} FROM evan_events WHERE position > $3 AND {ITEM} ORDER BY position LIMIT 1"
    if form == "ranged":
        return f"SELECT {C} FROM evan_events WHERE position > $3 AND (FALSE OR position = ANY(ARRAY(SELECT (SELECT t0.position FROM {T} t0 WHERE t0.tag = {PICK} AND t0.kind = kk AND t0.position > $3 AND {MATCHES} ORDER BY t0.position LIMIT 1) FROM unnest($1) AS kk))) ORDER BY position LIMIT 1"
    if form.startswith("merge-free"):
        return f"SELECT {C} FROM evan_events WHERE position = ({free(int(form[-1]))})"
    return f"SELECT {C} FROM evan_events WHERE position = {FIRST[form]}"

def check(form):
    """The check of an append: does the log hold an event of the item after a place"""
    if form == "today":
        return f"SELECT EXISTS (SELECT 1 FROM evan_events WHERE position > $3 AND {ITEM})"
    if form == "ranged":
        return f"SELECT EXISTS (SELECT 1 FROM {T} t0 WHERE t0.tag = {PICK} AND t0.kind = ANY($1) AND t0.position > $3 AND {MATCHES})"
    if form.startswith("merge-free"):
        return f"SELECT EXISTS ({free(int(form[-1]))})"
    return EXISTS[form]

def last(remainder, period): return f"((:top - {remainder}) / {period} * {period} + {remainder})"
FORMS = ("today", "ranged", "walk", "step", "step-sql", "merge", "merge-kind", "gin")
WARM = {"walk": "evan_walk({0}, {1}, 0)", "step": "evan_step({0}, {1}, 0)", "merge": "evan_merge({0}, {1}, 0)", "merge-kind": "evan_merge_kind({0}, {1}, 0, false)"}
A, R2, R3, AC, NO, A43, TM = "all", "region:2", "region:3", "account:42", "account:none", "account:43", "team:1"
B, G7, G9 = "band:3", "group:7", "group:9"
FAR = ("top-100000", ":top - 100000")
# An item and its places. A place is a label and the text of its value.
# `last` is the position of the last event of the item, so no event follows.
FIRST_LOG = [
 ([A, AC], [("0", "0"), ("42", "42"), ("last", last(42, 10000)), FAR]),
 ([A, NO], [("0", "0"), FAR]),
 ([A, R2], [("0", "0"), ("last", last(2, 20))]),
 ([R2, R3], [("0", "0"), FAR]),
 ([AC, TM], [("0", "0"), ("last", last(42, 10000))]),
 ([A43, TM], [("0", "0"), FAR]),
 ([A, R2, AC], [("0", "0"), ("last", last(42, 10000))]),
 ([A, R2, NO], [("0", "0"), FAR]),
]
MEDIUM_LOG = [
 ([B, G7], [("0", "0"), ("407", "407"), ("last", last(407, 10100)), FAR]),
 ([G7, G9], [("0", "0"), FAR]),
]
RELS = "('evan_events','evan_events_pkey','evan_events_tags_idx','evan_events_kind_position_idx','evan_event_tags','evan_event_tags_pkey')"
STAT = f"SELECT 'REL ' || c.relname || '=' || pg_stat_get_xact_blocks_fetched(c.oid) FROM pg_class c WHERE c.relname IN {RELS} ORDER BY c.relname;"
os.makedirs("cases", exist_ok=True)
for prefix, log, forms in (("c", FIRST_LOG, FORMS), ("m", MEDIUM_LOG, FORMS), ("x", FIRST_LOG, ("merge-free",)), ("y", MEDIUM_LOG, ("merge-free",))):
    i = 0
    for statement in (lookup, check):
        for tags, places in log:
            item = "'{" + ",".join(sorted(tags)) + "}'"
            for name, place in places:
                for form in forms:
                    text = statement(form + str(len(tags)) if form == "merge-free" else form)
                    call = f"({ALL}, {item}, {place})"
                    label = f"{statement.__name__} {'+'.join(tags)} after {name} | {form}"
                    answer = f"SELECT 'ANS ' || coalesce((SELECT z.position::text FROM ({text}) z), 'none')" if statement is lookup else f"SELECT 'ANS ' || (SELECT z.v::text FROM ({text}) z(v))"
                    out = ["\\timing off", "SET plan_cache_mode = force_generic_plan;", "SET max_parallel_workers_per_gather = 0;",
                           "SELECT max(position) AS top FROM evan_events \\gset",
                           f"PREPARE s(text[], text[], bigint) AS {text};", f"PREPARE a(text[], text[], bigint) AS {answer};"]
                    if form in WARM:
                        none = "'{" + ",".join(f"no:{n}" for n in range(len(tags))) + "}'"
                        out.append("SELECT " + WARM[form].format(ALL, none) + " AS warm;")
                    for run in range(3):
                        out += [f"\\echo == {label}", "BEGIN;", STAT.replace("REL ", "PRE "),
                                f"EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE s{call};", STAT, "ROLLBACK;"]
                    out.append(f"EXECUTE a{call};")
                    open(f"cases/{prefix}{i:03d}.sql", "w").write("\n".join(out) + "\n")
                    i += 1
    print(i, "cases with the prefix", prefix)
