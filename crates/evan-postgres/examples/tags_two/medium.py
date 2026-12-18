"""PROTOTYPE for aonyx-ai/evan#99, never merged: the cases for two tags of medium size

The log of schema_medium.sql gives each event two more tags. `group:<n>` is
one of 100 groups, and `band:<n>` is one of 101 bands, so each of these tags
has about 5,000 events, one in each 100 events of the log. `band:3` and
`group:7` have about 50 common events. `group:7` and `group:9` have none.
Run it in this directory after cases.py, and then `./medium.sh`.
"""
import cases as c
B, G7, G9 = "band:3", "group:7", "group:9"
RUNS = [(statement, tags, place) for statement, place in ((c.read, None), (c.lookup, "0"), (c.check, ":top - 100000")) for tags in ([B, G7], [G7, G9])]
i = 0
for statement, tags, place in RUNS:
    for form in ("today", "scan", "join", "ranged"):
        types, text, args = statement(form, tags)
        call = "s(" + ", ".join([c.ALL] + args + ([place] if place else [])) + ")"
        label = f"{statement.__name__} {'+'.join(tags)}{' after ' + place.replace(':top - ', 'top-') if place else ''} | {form}"
        out = ["\\timing off", "SET plan_cache_mode = force_generic_plan;", "SET max_parallel_workers_per_gather = 0;",
               "SELECT max(position) AS top FROM evan_events \\gset"]
        if form != "today": out.append("DROP INDEX evan_events_tags_idx;")
        out.append(f"PREPARE s({types}) AS {text};")
        for run in range(3):
            out += [f"\\echo == {label}", "BEGIN;", c.STAT.replace("REL ", "PRE "),
                    f"EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE {call};", c.STAT, "ROLLBACK;"]
        open(f"cases/m{i:03d}.sql", "w").write("\n".join(out) + "\n")
        i += 1
print(i, "cases of medium size")
