#!/usr/bin/env python3
"""PROTOTYPE for aonyx-ai/evan#83: summarize the plans that tags_plan.rs logs

Reads the log of the server on stdin. For each run, prints the plan of the
read of the selection and of the insert of the append: the scans that read
an index or a table, the pages that the statement reads, the pages of the
condition alone, its time on the server, and whether the plan is generic.

    docker logs evan-load-83 2>&1 | python3 tags_plan.py
"""

import json
import re
import sys

text = sys.stdin.read()
decoder = json.JSONDecoder()


def plans(text):
    for match in re.finditer(r"plan:\s*\n", text):
        start = match.end()
        while text[start] in " \t\n":
            start += 1
        try:
            plan, _ = decoder.raw_decode(text, start)
        except json.JSONDecodeError:
            continue
        yield plan


def pages(node):
    return node.get("Shared Hit Blocks", 0) + node.get("Shared Read Blocks", 0)


def walk(node):
    yield node
    for child in node.get("Plans", []):
        yield from walk(child)


def scans(node):
    found = []
    for each in walk(node):
        kind = each["Node Type"]
        if "Scan" not in kind or kind == "Subquery Scan":
            continue
        name = each.get("Index Name") or each.get("Relation Name")
        rows = each.get("Actual Rows", 0) * each.get("Actual Loops", 1)
        found.append(f"{kind.replace(' Scan', '')}:{name}({pages(each)}p,{rows:.0f}r)")
    return " ".join(found)


def generic(node):
    for each in walk(node):
        for key in ("Index Cond", "Filter", "Recheck Cond", "Join Filter", "Hash Cond"):
            if re.search(r"\$\d", each.get(key, "")):
                return "generic"
    return "custom"


def condition(node):
    for each in walk(node):
        if each.get("Parent Relationship") in ("InitPlan", "SubPlan") and "Scan" in json.dumps(each):
            if each.get("Subplan Name", "").startswith(("InitPlan 1", "InitPlan 2")) and "evan_events_pkey" in json.dumps(each) and "Index Only" in each["Node Type"]:
                continue
            return each
    return None


scenario = None
for plan in plans(text):
    query = plan.get("Query Text", "")
    marker = re.search(r"'evan-plan (.*)'::text", query)
    if marker:
        scenario = marker.group(1)
        continue
    if scenario is None:
        continue
    top = plan["Plan"]
    if query.lstrip().startswith("INSERT INTO evan_events") and "WHERE NOT EXISTS" in query:
        cond = condition(top)
        cond_pages = pages(cond) if cond else "-"
        print(f"{scenario:<44} {generic(top):<8} {plan.get('Execution Time', top.get('Actual Total Time')):8.3f} ms  {pages(top):6}p  cond {cond_pages}p  {scans(cond or top)}")
    elif query.lstrip().startswith("SELECT") and "ORDER BY position" in query and "evan_events" in query:
        print(f"{scenario:<44} {generic(top):<8} {plan.get('Execution Time', top.get('Actual Total Time')):8.3f} ms  {pages(top):6}p  {scans(top)}")
