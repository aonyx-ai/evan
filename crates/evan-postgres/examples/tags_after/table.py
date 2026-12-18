"""PROTOTYPE for aonyx-ai/evan#101, never merged: prints one row for each case and form

Reads the summaries that drive.sh wrote into `sum/`. Each column is a state
of the tables, and each value is the count of shared pages in the second run.
A `+` marks a run that also read pages of a temporary file. The script also
tells if the forms of a case gave different answers in a state.

    python3 table.py [first|ms|plan|rel]

`first` prints the pages of the first run, `ms` the median time, `plan` the
scans, and `rel` the pages of each table and index in the first run.
"""
import re, sys
STATES = ["st1", "st2", "st3", "st4", "st5", "mg1", "mg2", "mg3", "md2", "md3", "md4"]
what = sys.argv[1] if len(sys.argv) > 1 else "second"
rows = {}; order = []; answers = {}; failed = []
for st in STATES:
    try: lines = open(f"sum/{st}.txt").read().splitlines()
    except FileNotFoundError: continue
    for line in lines:
        if line.rstrip().endswith("FAILED"): failed.append(f"{st}: {line.strip()}"); continue
        m = re.match(r"(.+? \| [\w-]+)\s+([\d.]+) ms\s+pages (\S+)\s+ans=(\S+).*?\[(.*?)\]\s*(.*)", line)
        if not m: continue
        label, ms, pages, answer, rel, plan = m.groups()
        runs = pages.split("/")
        value = {"plan": plan, "rel": rel, "ms": ms, "first": runs[0]}.get(what, runs[1] + ("+" if "temp r=" in line else ""))
        if label not in rows: rows[label] = {}; order.append(label)
        rows[label][st] = value
        answers.setdefault((label.split(" | ")[0], st), {})[label.split(" | ")[1]] = answer
seen = [st for st in STATES if any(st in rows[l] for l in order)]
wide = what in ("plan", "rel")
print(f"{'case | form':52s} " + " ".join(f"{st:>9s}" for st in seen))
last = None
for label in order:
    case = label.split(" | ")[0]
    if last and case != last and not wide: print()
    last = case
    sep = "\n    " if wide else " "
    print(f"{label:52s}" + sep + sep.join(f"{st}: {rows[label].get(st, '-')}" if wide else f"{rows[label].get(st, '-'):>9s}" for st in seen))
print()
bad = [(k, v) for k, v in answers.items() if len(set(v.values())) > 1]
print(f"{len(answers)} cases in a state, {len(bad)} with different answers, {len(failed)} failed")
for k, v in bad: print("DIFFERENT", k, v)
for f in failed: print("FAILED", f)
