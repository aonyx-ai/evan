#!/bin/bash
# TASK for aonyx-ai/evan#103, never merged: builds three states of the second
# log of aonyx-ai/evan#99 and runs the cases in each state. md2 is the log
# after ANALYZE without a vacuum, md3 is after VACUUM ANALYZE, and md4 has
# 200,000 more events without ANALYZE.
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-read-103}
P() { "$D" exec "$C" psql -U postgres -X -q -v ON_ERROR_STOP=1 "$@"; }
for f in schema.sql tags.sql trigger.sql; do "$D" cp "$f" "$C:/$f"; done
"$D" exec "$C" rm -rf /cases; "$D" cp cases "$C:/cases"
P -c "CREATE DATABASE a"
P -d a -f /schema.sql -f /tags.sql -f /trigger.sql -c "SELECT fill(1, 500000)" >/dev/null
P -c "CREATE DATABASE b TEMPLATE a STRATEGY FILE_COPY"
P -d a -c "ANALYZE evan_events" -c "ANALYZE evan_event_tags"
./drive.sh a md2
P -c "DROP DATABASE a"
P -d b -c "VACUUM ANALYZE evan_events" -c "VACUUM ANALYZE evan_event_tags"
./drive.sh b md3
P -d b -c "SELECT fill(500001, 700000)" >/dev/null
./drive.sh b md4
P -c "DROP DATABASE b"
