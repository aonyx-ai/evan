"""PROTOTYPE for aonyx-ai/evan#101, never merged: writes extra.sql, the cases that need rows of their own

extra.sql runs in one copy of st3, the first log after a vacuum. It adds rows
for three tags to the table of tags only, and then runs VACUUM ANALYZE on
that table:

  half:0    each event with an even position, 250,000 events
  half:1    each event with an odd position, 250,000 events
  rare:odd  the events at the positions 4,999, 14,999, and so on, 50 events

Thus `half:0` and `half:1` are two tags that each have half of the log and
no common event. `half:0` and `rare:odd` are a frequent tag and a rare tag
that have rows in the whole log and no common event.

The file then runs the lookup of each form for these items, and for
`region:2` and `region:3` at places near the end of the log. A place near
the end is the state of a subscription that saved how far it looked on its
last call.

    python3 cases.py && python3 extra.py
    docker cp extra.sql evan-read-101:/extra.sql
    docker exec evan-read-101 psql -U postgres -c "CREATE DATABASE w_extra TEMPLATE st3 STRATEGY FILE_COPY"
    docker exec evan-read-101 psql -U postgres -d w_extra -f /extra.sql
"""
import glob, re
FORMS = ("today", "merge", "window", "window-seek")
ALL = "'{frequent.0,frequent.1,frequent.2,frequent.3,frequent.4,frequent.5,github.workflow_runs_imported,identity.linked}'"
statements = {}
for path in sorted(glob.glob("cases/[cws]*.sql")):
    text = open(path).read()
    label = re.search(r"== (lookup region:2\+region:3 after 0) \| ([\w-]+)\n", text)
    if label and label.group(2) in FORMS:
        statements[label.group(2)] = re.search(r"PREPARE s\(text\[\], text\[\], bigint\) AS (.*?);\nPREPARE a", text, re.S).group(1)
out = ["\\timing off", "SET plan_cache_mode = force_generic_plan;", "SET max_parallel_workers_per_gather = 0;",
       "INSERT INTO evan_event_tags (tag, kind, position) SELECT 'half:' || (position % 2), kind, position FROM evan_events;",
       "INSERT INTO evan_event_tags (tag, kind, position) SELECT 'rare:odd', kind, position FROM evan_events WHERE position % 10000 = 4999;",
       "VACUUM ANALYZE evan_event_tags;", "SELECT max(position) AS top FROM evan_events \\gset",
       f"SELECT evan_merge({ALL}, '{{no:0,no:1}}', 0) AS warm;"]
CASES = [("half:0+half:1", "{half:0,half:1}", [("0", "0"), ("top-100000", ":top - 100000")]),
         ("half:0+rare:odd", "{half:0,rare:odd}", [("0", "0")]),
         ("region:2+region:3", "{region:2,region:3}", [("top-100", ":top - 100"), ("top-1000", ":top - 1000"), ("top-10000", ":top - 10000")])]
for form in FORMS:
    out.append(f"PREPARE f_{form.replace('-', '_')}(text[], text[], bigint) AS {statements[form]};")
for name, tags, places in CASES:
    for place, value in places:
        for form in FORMS:
            if form == "today" and name.startswith("half"): continue
            for run in range(2):
                out += [f"\\echo == lookup {name} after {place} | {form}",
                        f"EXPLAIN (ANALYZE, BUFFERS, COSTS OFF, TIMING OFF, SUMMARY ON) EXECUTE f_{form.replace('-', '_')}({ALL}, '{tags}', {value});"]
open("extra.sql", "w").write("\n".join(out) + "\n")
print(len(out), "lines")
