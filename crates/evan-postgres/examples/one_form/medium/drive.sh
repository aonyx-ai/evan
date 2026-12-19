#!/bin/bash
# TASK for aonyx-ai/evan#103, never merged: runs each case in a fresh copy of
# one state, because a read in PostgreSQL 19.0 can mark a page as all-visible
# and thus change the state for the next case.
#
#   ./drive.sh <database> <label>
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-read-103}; db=$1; st=$2
P() { "$D" exec "$C" psql -U postgres -X -v ON_ERROR_STOP=1 "$@"; }
mkdir -p out; : > "out/$st.out"
P -d "$db" -c "SELECT relname, relpages, relallvisible, reltuples FROM pg_class WHERE relname IN ('evan_events','evan_event_tags') ORDER BY 1" >> "out/$st.out"
for f in cases/c*.sql; do
  P -q -c "CREATE DATABASE w TEMPLATE $db STRATEGY FILE_COPY"
  P -d w -f "/cases/$(basename "$f")" >> "out/$st.out" 2>&1
  P -q -c "DROP DATABASE w"
done
echo "#### $st"; grep -E "^ evan_event" "out/$st.out"; /usr/bin/python3 summarize.py "out/$st.out"
