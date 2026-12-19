#!/bin/bash
# TASK for aonyx-ai/evan#103, never merged: builds the states of
# aonyx-ai/evan#94 one after another, and runs the cases in each state. The
# container holds at most two copies of the log at a time.
#
#   docker run -d --name evan-read-103 -e POSTGRES_HOST_AUTH_METHOD=trust \
#       postgres:19.0 -c shared_buffers=1GB -c autovacuum=off
#   python3 cases.py && ./run.sh
#
# st1 to st5 have rows that the trigger wrote into the table of tags. mg1 to
# mg3 are a log that a migration gave its table of tags: never analyzed,
# after ANALYZE, after VACUUM ANALYZE.
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-read-103}
P() { "$D" exec "$C" psql -U postgres -X -q -v ON_ERROR_STOP=1 "$@"; }
for f in schema.sql tags.sql trigger.sql; do "$D" cp "$f" "$C:/$f"; done
"$D" exec "$C" rm -rf /cases; "$D" cp cases "$C:/cases"
P -c "CREATE DATABASE a"
P -d a -f /schema.sql -f /tags.sql -f /trigger.sql -c "SELECT fill(1, 500000)" >/dev/null
./drive.sh a st1
P -c "CREATE DATABASE b TEMPLATE a STRATEGY FILE_COPY"
P -d a -c "ANALYZE evan_events" -c "ANALYZE evan_event_tags"
./drive.sh a st2
P -c "DROP DATABASE a"
P -d b -c "VACUUM ANALYZE evan_events" -c "VACUUM ANALYZE evan_event_tags"
./drive.sh b st3
P -d b -c "SELECT fill(500001, 700000)" >/dev/null
./drive.sh b st4
P -d b -c "ANALYZE evan_events" -c "ANALYZE evan_event_tags"
./drive.sh b st5
P -c "DROP DATABASE b"
P -c "CREATE DATABASE m"
P -d m -f /schema.sql -c "SELECT fill(1, 500000)" -c "VACUUM ANALYZE evan_events" >/dev/null
P -d m -f /tags.sql -c "INSERT INTO evan_event_tags (tag, kind, position) SELECT DISTINCT tag, kind, position FROM evan_events, unnest(tags) AS tag" -f /trigger.sql
./drive.sh m mg1
P -c "CREATE DATABASE n TEMPLATE m STRATEGY FILE_COPY"
P -d m -c "ANALYZE evan_event_tags"
./drive.sh m mg2
P -c "DROP DATABASE m"
P -d n -c "VACUUM ANALYZE evan_event_tags"
./drive.sh n mg3
P -c "DROP DATABASE n"
