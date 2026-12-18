"""PROTOTYPE for aonyx-ai/evan#99, never merged: writes one file for each case and form

A case is one statement of the store for a query item with two or more tags:
the read of a selection, the lookup of a transactional subscription, or the
check of an append. Each file prepares the statement and runs it three times
under EXPLAIN ANALYZE with a forced generic plan. Run it in this directory
before drive.sh.

The forms:

  today   the condition of today, `kind = ANY(...) AND tags @> ...`, which
          reads the GIN index
  join    the first tag selects rows of the table of tags, and each other tag
          is a join on its primary key
  filter  the first tag selects rows of the table of tags, and `tags @> ...`
          on the row of the event examines the other tags
  rarest  a count of at most 1,000 rows of each tag selects the first tag for
          the filter, with the count of aonyx-ai/evan#94
  ranged  as rarest, but the count gives the tag as a range and an order, so
          that PostgreSQL reads the count from the index in its order
  merged  only for the lookup: as ranged, but one walk reads the rows of the
          selected tag in the order of their positions over all kinds, and the
          filter examines each row after the merge of the kinds. The other
          forms of the lookup find the first event of each kind apart.
  scan    the condition of today without the GIN index, for the items whose
          tags each have more than 1,000 rows. PostgreSQL then reads the table
          of events or walks its primary key.
  merged-limit  as merged, but the walk of each kind has a limit that the
          planner cannot know. Without statistics, PostgreSQL then also reads
          the index in its order, and not each row of the tag with a sort.

Each form except `today` runs after `DROP INDEX evan_events_tags_idx`,
because its design has no GIN index.
"""
import os
C = "position, id, kind, tags, payload, metadata, recorded_at"
ALL = "'{frequent.0,frequent.1,frequent.2,frequent.3,frequent.4,frequent.5,github.workflow_runs_imported,identity.linked}'"
TWO = "'{frequent.1,frequent.2}'"
T = "evan_event_tags"
COUNT = {
 "rarest": f"SELECT 1 FROM {T} p WHERE p.tag = c.tag LIMIT 1000",
 "ranged": f"SELECT 1 FROM {T} p WHERE p.tag >= c.tag AND p.tag <= c.tag ORDER BY p.tag, p.kind, p.position LIMIT 1000",
}

def arr(tags): return "'{" + ",".join(tags) + "}'"
def lit(tag): return f"'{tag}'"
def pick(form, param): return f"(SELECT c.tag FROM unnest({param}) AS c(tag) ORDER BY (SELECT count(*) FROM ({COUNT[form]}) n), c.tag LIMIT 1)"
def joins(n): return "".join(f" JOIN {T} t{i} ON t{i}.tag = ${i + 2} AND t{i}.kind = t0.kind AND t{i}.position = t0.position" for i in range(1, n))
def matches(param): return f"(SELECT e.tags @> {param} FROM evan_events e WHERE e.position = t0.position)"

def read(form, tags):
    """The read of a selection: each event of the item, in the order of the log"""
    n = len(tags)
    if form in ("today", "scan"):
        return "text[], text[]", f"SELECT {C} FROM evan_events WHERE (FALSE OR (kind = ANY($1) AND tags @> $2)) ORDER BY position", [arr(tags)]
    if form == "join":
        return "text[]" + ", text" * n, f"SELECT {C} FROM evan_events WHERE (FALSE OR position = ANY(ARRAY(SELECT t0.position FROM {T} t0{joins(n)} WHERE t0.tag = $2 AND t0.kind = ANY($1)))) ORDER BY position", [lit(t) for t in tags]
    if form == "filter":
        return "text[], text, text[]", f"SELECT {C} FROM evan_events WHERE (FALSE OR (position = ANY(ARRAY(SELECT t0.position FROM {T} t0 WHERE t0.tag = $2 AND t0.kind = ANY($1))) AND tags @> $3)) ORDER BY position", [lit(tags[0]), arr(tags[1:])]
    return "text[], text[]", f"SELECT {C} FROM evan_events WHERE (FALSE OR (position = ANY(ARRAY(SELECT t0.position FROM {T} t0 WHERE t0.tag = {pick(form, '$2')} AND t0.kind = ANY($1))) AND tags @> $2)) ORDER BY position", [arr(tags)]

def lookup(form, tags):
    """The lookup of a transactional subscription: the first event of the item after a place"""
    n = len(tags)
    def each_kind(place, body): return f"SELECT {C} FROM evan_events WHERE position > {place} AND (FALSE OR position = ANY(ARRAY(SELECT ({body} ORDER BY t0.position LIMIT 1) FROM unnest($1) AS kk))) ORDER BY position LIMIT 1"
    if form in ("today", "scan"):
        return "text[], text[], bigint", f"SELECT {C} FROM evan_events WHERE position > $3 AND (FALSE OR (kind = ANY($1) AND tags @> $2)) ORDER BY position LIMIT 1", [arr(tags)]
    if form == "join":
        p = f"${n + 2}"
        return "text[]" + ", text" * n + ", bigint", each_kind(p, f"SELECT t0.position FROM {T} t0{joins(n)} WHERE t0.tag = $2 AND t0.kind = kk AND t0.position > {p}"), [lit(t) for t in tags]
    if form == "filter":
        return "text[], text, text[], bigint", each_kind("$4", f"SELECT t0.position FROM {T} t0 WHERE t0.tag = $2 AND t0.kind = kk AND t0.position > $4 AND {matches('$3')}"), [lit(tags[0]), arr(tags[1:])]
    if form in ("merged", "merged-limit"):
        limit = " LIMIT (SELECT 9223372036854775807)" if form == "merged-limit" else ""
        walks = " UNION ALL ".join(f"(SELECT t0.position FROM {T} t0 WHERE t0.tag = (SELECT tag FROM r) AND t0.kind = ($1)[{k}] AND t0.position > $3 ORDER BY t0.position{limit})" for k in range(1, 9))
        return "text[], text[], bigint", f"WITH r AS MATERIALIZED (SELECT {pick('ranged', '$2')} AS tag) SELECT {C} FROM evan_events WHERE position = (SELECT u.position FROM (SELECT x.position FROM ({walks}) x ORDER BY x.position OFFSET 0) u WHERE (SELECT e.tags @> $2 FROM evan_events e WHERE e.position = u.position) ORDER BY u.position LIMIT 1)", [arr(tags)]
    return "text[], text[], bigint", each_kind("$3", f"SELECT t0.position FROM {T} t0 WHERE t0.tag = {pick(form, '$2')} AND t0.kind = kk AND t0.position > $3 AND {matches('$2')}"), [arr(tags)]

def check(form, tags):
    """The check of an append: does the log hold an event of the item after a place"""
    n = len(tags)
    if form in ("today", "scan"):
        return "text[], text[], bigint", "SELECT EXISTS (SELECT 1 FROM evan_events WHERE position > $3 AND (FALSE OR (kind = ANY($1) AND tags @> $2)))", [arr(tags)]
    if form == "join":
        return "text[]" + ", text" * n + ", bigint", f"SELECT EXISTS (SELECT 1 FROM {T} t0{joins(n)} WHERE t0.tag = $2 AND t0.kind = ANY($1) AND t0.position > ${n + 2})", [lit(t) for t in tags]
    if form == "filter":
        return "text[], text, text[], bigint", f"SELECT EXISTS (SELECT 1 FROM {T} t0 WHERE t0.tag = $2 AND t0.kind = ANY($1) AND t0.position > $4 AND {matches('$3')})", [lit(tags[0]), arr(tags[1:])]
    return "text[], text[], bigint", f"SELECT EXISTS (SELECT 1 FROM {T} t0 WHERE t0.tag = {pick(form, '$2')} AND t0.kind = ANY($1) AND t0.position > $3 AND {matches('$2')})", [arr(tags)]

A, R2, R3, AC, NO, A43, TM = "all", "region:2", "region:3", "account:42", "account:none", "account:43", "team:1"
# A scenario: the statement, the kinds, the orders of the tags, and the place.
# A form that does not depend on the order of the tags runs only the first order.
SCENARIOS = [
 (read, ALL, [[A, AC], [AC, A]], None),
 (read, TWO, [[A, R2], [R2, A]], None),
 (read, ALL, [[AC, TM], [TM, AC]], None),
 (read, ALL, [[A43, TM], [TM, A43]], None),
 (read, ALL, [[AC, A, R2], [A, R2, AC]], None),
 (read, TWO, [[R2, R3]], None),
 (lookup, ALL, [[A, AC], [AC, A]], "0"),
 (lookup, ALL, [[A, AC], [AC, A]], ":top - 100"),
 (lookup, ALL, [[A, NO], [NO, A]], "0"),
 (lookup, ALL, [[A, R2], [R2, A]], "0"),
 (lookup, ALL, [[R2, R3]], "0"),
 (lookup, ALL, [[AC, TM], [TM, AC]], "0"),
 (lookup, ALL, [[A43, TM], [TM, A43]], "0"),
 (lookup, ALL, [[A, R2, AC], [AC, A, R2]], "0"),
 (lookup, ALL, [[A, R2, NO]], "0"),
 (check, ALL, [[A, AC], [AC, A]], ":top - 100"),
 (check, ALL, [[A, AC], [AC, A]], ":top - 100000"),
 (check, ALL, [[A, NO], [NO, A]], ":top - 100000"),
 (check, ALL, [[A, R2], [R2, A]], ":top - 100"),
 (check, ALL, [[R2, R3]], ":top - 100000"),
 (check, ALL, [[AC, TM]], ":top - 100000"),
 (check, ALL, [[A43, TM], [TM, A43]], ":top - 100000"),
 (check, ALL, [[A, R2, NO]], ":top - 100000"),
]
ORDERED = ("join", "filter")
RELS = "('evan_events','evan_events_pkey','evan_events_tags_idx','evan_events_kind_position_idx','evan_event_tags','evan_event_tags_pkey')"
STAT = f"SELECT 'REL ' || c.relname || '=' || pg_stat_get_xact_blocks_fetched(c.oid) FROM pg_class c WHERE c.relname IN {RELS} ORDER BY c.relname;"
os.makedirs("cases", exist_ok=True)
# The cases of the two merged forms come last, so that the numbers of the other cases stay.
RUNS = [(scenario, form) for scenario in SCENARIOS for form in ("today", "join", "filter", "rarest", "ranged")]
RUNS += [(scenario, form) for form in ("merged", "merged-limit") for scenario in SCENARIOS if scenario[0] is lookup]
FREQUENT = ({A, R2}, {R2, R3})
RUNS += [(scenario, "scan") for scenario in SCENARIOS if set(scenario[2][0]) in FREQUENT]
i = 0
for (statement, kinds, orders, place), form in RUNS:
    for tags in orders if form in ORDERED else orders[:1]:
        types, text, args = statement(form, tags)
        call = "s(" + ", ".join([kinds] + args + ([place] if place else [])) + ")"
        label = f"{statement.__name__} {'+'.join(tags)}{' after ' + place.replace(':top - ', 'top-') if place else ''} | {form}"
        out = ["\\timing off", "SET plan_cache_mode = force_generic_plan;", "SET max_parallel_workers_per_gather = 0;",
               "SELECT max(position) AS top FROM evan_events \\gset"]
        if form != "today": out.append("DROP INDEX evan_events_tags_idx;")
        out.append(f"PREPARE s({types}) AS {text};")
        for run in range(3):
            out += [f"\\echo == {label}", "BEGIN;", STAT.replace("REL ", "PRE "),
                    f"EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE {call};", STAT, "ROLLBACK;"]
        open(f"cases/c{i:03d}.sql", "w").write("\n".join(out) + "\n")
        i += 1
print(i, "cases")
