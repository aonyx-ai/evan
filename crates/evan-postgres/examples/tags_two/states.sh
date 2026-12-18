#!/bin/bash
# PROTOTYPE for aonyx-ai/evan#99, never merged: builds each state of the
# tables as a database of its own, in a container that runs PostgreSQL 19.0.
#
#   docker run -d --name evan-read-99 -e POSTGRES_HOST_AUTH_METHOD=trust \
#       postgres:19.0 -c shared_buffers=1GB -c autovacuum=off
#   python3 cases.py && ./states.sh && ./drive.sh st1
#
# The log is the log of aonyx-ai/evan#94, with one more tag: each event whose
# number is 42 modulo 5,000 also has the tag `team:1`. Thus `team:1` and
# `account:42` are two rare tags with 50 common events, and `team:1` and
# `account:43` are two rare tags with no common event.
#
# st1 to st5 are the five states of aonyx-ai/evan#88, with rows that the
# trigger wrote into the table of tags. mg1 to mg3 are a log that a migration
# gave its table of tags: never analyzed, after ANALYZE, after VACUUM ANALYZE.
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-read-99}
P() { "$D" exec "$C" psql -U postgres -X -q -v ON_ERROR_STOP=1 "$@"; }
for f in schema.sql tags.sql trigger.sql; do "$D" cp "$f" "$C:/$f"; done

P -c "CREATE DATABASE st1"
P -d st1 -f /schema.sql -f /tags.sql -f /trigger.sql -c "SELECT fill(1, 500000)" >/dev/null
P -c "CREATE DATABASE st2 TEMPLATE st1 STRATEGY FILE_COPY" -c "CREATE DATABASE st3 TEMPLATE st1 STRATEGY FILE_COPY"
P -d st2 -c "ANALYZE evan_events" -c "ANALYZE evan_event_tags"
P -d st3 -c "VACUUM ANALYZE evan_events" -c "VACUUM ANALYZE evan_event_tags"
P -c "CREATE DATABASE st4 TEMPLATE st3 STRATEGY FILE_COPY"
P -d st4 -c "SELECT fill(500001, 700000)" >/dev/null
P -c "CREATE DATABASE st5 TEMPLATE st4 STRATEGY FILE_COPY"
P -d st5 -c "ANALYZE evan_events" -c "ANALYZE evan_event_tags"

P -c "CREATE DATABASE mg1"
P -d mg1 -f /schema.sql -c "SELECT fill(1, 500000)" -c "VACUUM ANALYZE evan_events" >/dev/null
P -d mg1 -f /tags.sql -c "INSERT INTO evan_event_tags (tag, kind, position) SELECT DISTINCT tag, kind, position FROM evan_events, unnest(tags) AS tag" -f /trigger.sql
P -c "CREATE DATABASE mg2 TEMPLATE mg1 STRATEGY FILE_COPY" -c "CREATE DATABASE mg3 TEMPLATE mg1 STRATEGY FILE_COPY"
P -d mg2 -c "ANALYZE evan_event_tags"
P -d mg3 -c "VACUUM ANALYZE evan_event_tags"
