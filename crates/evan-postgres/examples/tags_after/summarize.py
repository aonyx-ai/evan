"""PROTOTYPE for aonyx-ai/evan#101, never merged: prints one line for each case and form

Reads the output that drive.sh wrote for one state. Each line gives the
median time, the shared pages of the three runs, the answer, the heap
fetches, the pages of temporary files, the pages of each table and index in
the first run, and the scans of the plan. A function hides its plan, so its
line shows only the scan of the outer statement.
"""
import re, sys
SHORT = {"evan_events": "ev", "evan_events_pkey": "ev_pk", "evan_events_tags_idx": "gin", "evan_events_kind_position_idx": "ev_kind", "evan_event_tags": "tg", "evan_event_tags_pkey": "tg_pk", "evan_event_tag_pairs": "pr", "evan_event_tag_pairs_pkey": "pr_pk"}
runs = {}; order = []; answers = {}; cur = None; label = None
for line in open(sys.argv[1]):
    if line.startswith("== "):
        label = line[3:].strip(); cur = {"tmp": "", "buf": None, "ms": None, "nodes": [], "rel": {}, "pre": {}, "hf": 0}
        runs.setdefault(label, []).append(cur)
        if label not in order: order.append(label)
        continue
    if cur is None: continue
    m = re.search(r"ANS (\S+)", line)
    if m: answers[label] = m.group(1); continue
    m = re.search(r"PRE (\w+)=(\d+)", line)
    if m: cur["pre"][SHORT[m.group(1)]] = int(m.group(2)); continue
    m = re.search(r"REL (\w+)=(\d+)", line)
    if m: cur["rel"][SHORT[m.group(1)]] = int(m.group(2)); continue
    m = re.search(r"Buffers: shared (.*)", line)
    if m and cur["buf"] is None:
        shared = m.group(1).split(", temp")[0]
        cur["buf"] = sum(int(x) for x in re.findall(r"(?:hit|read)=(\d+)", shared))
        t = re.search(r"temp read=(\d+) written=(\d+)", m.group(1))
        if t: cur["tmp"] = f"temp r={t.group(1)} w={t.group(2)}"
    m = re.search(r"Execution Time: ([\d.]+)", line)
    if m: cur["ms"] = float(m.group(1))
    m = re.search(r"Heap Fetches: (\d+)", line)
    if m: cur["hf"] += int(m.group(1))
    m = re.search(r"([A-Z][A-Za-z ]+?) (?:using|on) (\w+)", line)
    if m and "Scan" in m.group(1):
        kind = m.group(1).replace(" Scan", "").replace("Index Only", "IdxOnly").replace("Bitmap Index", "BmpIdx").replace("Bitmap Heap", "BmpHeap").strip(); cur["nodes"].append(f"{kind}:{SHORT.get(m.group(2), m.group(2))}")
    for j in ("Hash Join", "Merge Join", "Nested Loop", "Sort", "Hash Semi", "BitmapAnd", "Recursive Union"):
        if re.search(r"(->|^)\s*" + j + r"\b", line) and j not in cur["nodes"]: cur["nodes"].append(j)
for l in order:
    r = runs[l]; first = r[0]
    if any(x["ms"] is None or x["buf"] is None for x in r): print(f"{l:58s} FAILED"); continue
    rel = " ".join(f"{k}={v - first['pre'].get(k, 0)}" for k, v in first["rel"].items() if v - first['pre'].get(k, 0) > 0)
    bufs = "/".join(str(x["buf"]) for x in r); hfs = "/".join(str(x["hf"]) for x in r)
    print(f"{l:58s} {sorted(x['ms'] for x in r)[1]:9.2f} ms  pages {bufs:26s} ans={answers.get(l, '?'):8s} hf={hfs:14s} {first['tmp']:22s} [{rel}]  {' '.join(dict.fromkeys(first['nodes']))}")
