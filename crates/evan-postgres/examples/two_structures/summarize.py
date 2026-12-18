#!/usr/bin/env python3
"""PROTOTYPE for aonyx-ai/evan#102, never merged: prints one line for each
run in `results`, with the values that the answer of the ticket gives.

    ./summarize.py [results]
"""
import pathlib
import re
import sys


def numbers(line):
    return [float(x) for x in re.findall(r"-?\d+(?:\.\d+)?", line)]


def stats(line):
    mean, _, p50, _, p95, _, p99, max_ = numbers(line)[-8:]
    return {"mean": mean, "p50": p50, "p95": p95, "p99": p99, "max": max_}


def parse(path):
    run = {"name": path.stem, "inserts": []}
    for line in path.read_text().splitlines():
        key = line.split()[0] if line.split() else ""
        if key == "appends/s":
            values = numbers(line)
            run["rate"], run["outdated"], run["busy"] = values[0], values[3], values[4]
        elif key in ("all", "plain", "cond", "select", "begin", "lock", "insert", "commit", "held"):
            if "mean" in line:
                run[key] = stats(line)
        elif key == "slowest":
            run["slowest"] = line.split(":", 1)[1].strip()
        elif key == "wal" and "flushes" in line:
            values = numbers(line)
            run["flush"], run["per_flush"] = values[1], values[2]
        elif key == "wal" and "per append" in line:
            run["wal_bytes"] = numbers(line)[-1]
        elif key in ("before:", "after:"):
            pending = re.search(r"pending list (\d+) pages", line)
            run[key[:-1]] = int(pending.group(1)) if pending else None
            if key == "after:":
                run["autovacuum"] = bool(re.search(r"auto(vacuum|analyze) \d", line))
        elif line.startswith("other containers"):
            busy = line.split(":", 1)[1].strip()
            if busy:
                run["others"] = (run.get("others", "") + " " + busy).strip()
        elif "INSERT INTO evan_events" in line:
            values = numbers(line.split("INSERT")[0])
            run["inserts"].append((values[2], values[0], values[1]))
    return run


def main():
    root = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else pathlib.Path(__file__).parent / "results")
    header = (
        "run", "appends/s", "busy %", "all p50", "all p99", "all max", "held mean", "insert mean",
        "insert max", "commit mean", "flush mean", "WAL bytes", "pending", "autovacuum",
        "server insert plain", "server insert cond", "busy containers",
    )
    print(" | ".join(header))
    for path in sorted(root.glob("*.txt")):
        run = parse(path)
        if "rate" not in run:
            print(f"{run['name']} | no result")
            continue
        inserts = sorted(run["inserts"], reverse=True)
        plain = f"{inserts[0][1]:.3f} (max {inserts[0][2]:.1f})" if inserts else "-"
        cond = f"{inserts[1][1]:.3f} (max {inserts[1][2]:.1f})" if len(inserts) > 1 else "-"
        pending = "-" if run.get("before") is None else f"{run['before']} -> {run['after']}"
        print(" | ".join([
            run["name"], f"{run['rate']:.1f}", f"{run['busy']:.1f}",
            f"{run['all']['p50']:.1f}", f"{run['all']['p99']:.1f}", f"{run['all']['max']:.1f}",
            f"{run['held']['mean']:.2f}", f"{run['insert']['mean']:.2f}", f"{run['insert']['max']:.1f}",
            f"{run['commit']['mean']:.2f}", f"{run['flush']:.2f}", f"{run['wal_bytes']:.0f}",
            pending, "yes" if run.get("autovacuum") else "no", plain, cond, run.get("others", "-"),
        ]))


main()
