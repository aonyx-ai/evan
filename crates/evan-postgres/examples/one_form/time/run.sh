#!/bin/bash
# TASK for aonyx-ai/evan#103, never merged: builds two states of the second
# log and runs the cases that measure the time of a selection with two items.
# md2 is the log after ANALYZE without a vacuum, and md3 is after VACUUM
# ANALYZE.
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
P -c "DROP DATABASE b"
