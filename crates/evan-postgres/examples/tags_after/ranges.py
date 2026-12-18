"""PROTOTYPE for aonyx-ai/evan#101, never merged: prints one Markdown row for each case

Reads the summaries in `sum/`. Each cell gives the range of the shared pages
of one form over the states.

    python3 ranges.py [first|second] [all|stats]

`first` takes the first run in a fresh copy of each state, and `second`
takes the second run. `stats` leaves out the state without statistics, st1.
"""
import re, sys
STATES = ["st1", "st2", "st3", "st4", "st5", "mg1", "mg2", "mg3", "md2", "md3", "md4"]
FORMS = ["today", "ranged", "walk", "step", "merge", "merge-kind", "merge-free", "window", "window-seek", "gin"]
run = 0 if (sys.argv[1] if len(sys.argv) > 1 else "second") == "first" else 1
states = [s for s in STATES if s != "st1"] if (sys.argv[2] if len(sys.argv) > 2 else "stats") == "stats" else STATES
pages = {}; answers = {}; order = []
for st in states:
    for line in open(f"sum/{st}.txt"):
        m = re.match(r"(.+?) \| ([\w-]+)\s+[\d.]+ ms\s+pages (\d+)/(\d+)/(\d+)\s+ans=(\S+)", line)
        if not m: continue
        case = m.group(1)
        if case not in order: order.append(case)
        pages.setdefault((case, m.group(2)), []).append(int(m.group(3 + run)))
        answers.setdefault(case, set()).add(m.group(6))
def cell(values):
    if not values: return ""
    lo, hi = min(values), max(values)
    return f"{lo:,}" if lo == hi else f"{lo:,} to {hi:,}"
print("| Statement | Tags of the item | Place | Answer | " + " | ".join(FORMS) + " |")
print("| --- | --- | --- | --- | " + " | ".join("---" for _ in FORMS) + " |")
for case in order:
    statement, tags, _, place = case.split(" ", 3)
    answer = sorted(answers[case], key=lambda a: (len(a), a))
    print(f"| {statement} | `{tags.replace('+', '`, `')}` | {place} | {' or '.join(answer)} | " + " | ".join(cell(pages.get((case, f), [])) for f in FORMS) + " |")
