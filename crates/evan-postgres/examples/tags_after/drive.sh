#!/bin/bash
# PROTOTYPE for aonyx-ai/evan#101, never merged: runs each case in a fresh
# copy of one state, because a read in PostgreSQL 19.0 can mark a page as
# all-visible and thus change the state for the next case. With ONE_COPY=1,
# all cases run in one copy, which is correct only for a state after a vacuum.
#
#   ./drive.sh st2 c
#   ONE_COPY=1 ./drive.sh st3 c
#   APPEND=1 CASES="cases/c149.sql cases/c150.sql" ./drive.sh st2 c
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-read-101}; st=$1; prefix=${2:-c}; w="w_$st"
P() { "$D" exec "$C" psql -U postgres -X -v ON_ERROR_STOP=1 "$@"; }
copy() { P -q -c "DROP DATABASE IF EXISTS $w" -c "CREATE DATABASE $w TEMPLATE $st STRATEGY FILE_COPY" 2>/dev/null; }
"$D" exec "$C" rm -rf "/cases_$st"; "$D" cp cases "$C:/cases_$st"
mkdir -p out
[ -n "${APPEND:-}" ] || : > "out/$st.out"
[ -n "${APPEND:-}" ] || P -d "$st" -c "SELECT relname, relpages, relallvisible, reltuples FROM pg_class WHERE relname IN ('evan_events','evan_event_tags') ORDER BY 1" >> "out/$st.out"
[ -z "${ONE_COPY:-}" ] || copy
for f in ${CASES:-cases/$prefix*.sql}; do
  [ -n "${ONE_COPY:-}" ] || copy
  P -d "$w" -f "/cases_$st/$(basename "$f")" >> "out/$st.out" 2>&1 || echo "FAILED $f" >> "out/$st.out"
done
P -q -c "DROP DATABASE IF EXISTS $w"
echo "#### $st"; grep -E "^ evan_event" "out/$st.out"; "${PYTHON:-python3}" summarize.py "out/$st.out"
