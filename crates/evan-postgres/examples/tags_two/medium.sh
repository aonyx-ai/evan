#!/bin/bash
# PROTOTYPE for aonyx-ai/evan#99, never merged: builds three states of the log
# of schema_medium.sql and runs the cases of medium.py in each.
#
#   python3 cases.py && python3 medium.py && ./medium.sh
#
# md2 is the log after ANALYZE without a vacuum, md3 is after VACUUM ANALYZE,
# and md4 has 200,000 more events without ANALYZE.
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-read-99}
P() { "$D" exec "$C" psql -U postgres -X -q -v ON_ERROR_STOP=1 "$@"; }
for f in schema_medium.sql tags.sql trigger.sql; do "$D" cp "$f" "$C:/$f"; done
P -c "CREATE DATABASE md2"
P -d md2 -f /schema_medium.sql -f /tags.sql -f /trigger.sql -c "SELECT fill(1, 500000)" >/dev/null
P -c "CREATE DATABASE md3 TEMPLATE md2 STRATEGY FILE_COPY"
P -d md2 -c "ANALYZE evan_events" -c "ANALYZE evan_event_tags"
P -d md3 -c "VACUUM ANALYZE evan_events" -c "VACUUM ANALYZE evan_event_tags"
P -c "CREATE DATABASE md4 TEMPLATE md3 STRATEGY FILE_COPY"
P -d md4 -c "SELECT fill(500001, 700000)" >/dev/null
for st in md2 md3 md4; do CASES="$(ls cases/m*.sql | tr '\n' ' ')" ./drive.sh "$st" > "sum/$st.txt" 2>&1 & done; wait
