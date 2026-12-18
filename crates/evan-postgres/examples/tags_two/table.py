"""PROTOTYPE for aonyx-ai/evan#99, never merged: prints one row for each case and form

Reads the summaries that drive.sh wrote into `sum/`. Each column is a state
of the tables, and each value is the count of shared pages in the second run.
A `+` marks a run that also read pages of a temporary file.

    python3 table.py [first|plan]

`first` prints the pages of the first run, and `plan` prints the scans.
"""
import re, sys
STATES = ["st1", "st2", "st3", "st4", "st5", "mg1", "mg2", "mg3", "md2", "md3", "md4"]
what = sys.argv[1] if len(sys.argv) > 1 else "second"
rows = {}; order = []
for st in STATES:
    try: lines = open(f"sum/{st}.txt").read().splitlines()
    except FileNotFoundError: continue
    for line in lines:
        m = re.match(r"(.+? \| [\w-]+)\s+[\d.]+ ms\s+pages (\S+)\s+rows=\s*(\d+).*?(temp r=\d+)?\s*\[.*?\]\s*(.*)", line)
        if not m: continue
        label, pages, events, _, plan = m.groups()
        temp = "temp r=" in line
        runs = pages.split("/")
        value = plan if what == "plan" else (runs[0] if what == "first" else runs[1]) + ("+" if temp else "")
        if label not in rows: rows[label] = {"events": events}; order.append(label)
        rows[label][st] = value
seen = [st for st in STATES if any(st in rows[l] for l in order)]
print(f"{'case | form':56s} " + " ".join(f"{st:>9s}" for st in seen))
last = None
for label in order:
    case = label.split(" | ")[0]
    if last and case.split(" ")[0:2] != last.split(" ")[0:2] and what != "plan": print()
    last = case
    sep = "\n    " if what == "plan" else " "
    print(f"{label:56s}" + sep + sep.join(f"{rows[label].get(st, '-'):>9s}" if what != "plan" else f"{st}: {rows[label].get(st, '-')}" for st in seen))
