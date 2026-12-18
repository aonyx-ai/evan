#!/bin/bash
# PROTOTYPE for aonyx-ai/evan#101, never merged: builds each state of the two
# logs of aonyx-ai/evan#99 as a database of its own, with the functions of
# forms.sql, in a container that runs PostgreSQL 19.0.
#
#   docker run -d --name evan-read-101 -e POSTGRES_HOST_AUTH_METHOD=trust \
#       postgres:19.0 -c shared_buffers=1GB -c autovacuum=off
#   python3 cases.py && ./states.sh && ./run.sh main && ./run.sh free \
#       && ./run.sh window && ./run.sh seek && ./pairs.sh && ./pairs.sh run
#
# st1 to st5 are the five states with rows that the trigger wrote into the
# table of tags. mg1 to mg3 are a log that a migration gave its table of
# tags. md2 to md4 are the second log, in which each event has two more tags.
# ../tags_two/states.sh and ../tags_two/medium.sh describe each state.
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-read-101}
P() { "$D" exec "$C" psql -U postgres -X -q -v ON_ERROR_STOP=1 "$@"; }
for f in schema.sql schema_medium.sql tags.sql trigger.sql; do "$D" cp "../tags_two/$f" "$C:/$f"; done
"$D" cp forms.sql "$C:/forms.sql"

P -c "CREATE DATABASE st1"
P -d st1 -f /schema.sql -f /tags.sql -f /trigger.sql -f /forms.sql -c "SELECT fill(1, 500000)" >/dev/null
P -c "CREATE DATABASE st2 TEMPLATE st1 STRATEGY FILE_COPY" -c "CREATE DATABASE st3 TEMPLATE st1 STRATEGY FILE_COPY"
P -d st2 -c "ANALYZE evan_events" -c "ANALYZE evan_event_tags"
P -d st3 -c "VACUUM ANALYZE evan_events" -c "VACUUM ANALYZE evan_event_tags"
P -c "CREATE DATABASE st4 TEMPLATE st3 STRATEGY FILE_COPY"
P -d st4 -c "SELECT fill(500001, 700000)" >/dev/null
P -c "CREATE DATABASE st5 TEMPLATE st4 STRATEGY FILE_COPY"
P -d st5 -c "ANALYZE evan_events" -c "ANALYZE evan_event_tags"

P -c "CREATE DATABASE mg1"
P -d mg1 -f /schema.sql -f /forms.sql -c "SELECT fill(1, 500000)" -c "VACUUM ANALYZE evan_events" >/dev/null
P -d mg1 -f /tags.sql -c "INSERT INTO evan_event_tags (tag, kind, position) SELECT DISTINCT tag, kind, position FROM evan_events, unnest(tags) AS tag" -f /trigger.sql
P -c "CREATE DATABASE mg2 TEMPLATE mg1 STRATEGY FILE_COPY" -c "CREATE DATABASE mg3 TEMPLATE mg1 STRATEGY FILE_COPY"
P -d mg2 -c "ANALYZE evan_event_tags"
P -d mg3 -c "VACUUM ANALYZE evan_event_tags"

P -c "CREATE DATABASE md2"
P -d md2 -f /schema_medium.sql -f /tags.sql -f /trigger.sql -f /forms.sql -c "SELECT fill(1, 500000)" >/dev/null
P -c "CREATE DATABASE md3 TEMPLATE md2 STRATEGY FILE_COPY"
P -d md2 -c "ANALYZE evan_events" -c "ANALYZE evan_event_tags"
P -d md3 -c "VACUUM ANALYZE evan_events" -c "VACUUM ANALYZE evan_event_tags"
P -c "CREATE DATABASE md4 TEMPLATE md3 STRATEGY FILE_COPY"
P -d md4 -c "SELECT fill(500001, 700000)" >/dev/null
P -At -c "SELECT datname || ' ' || pg_size_pretty(pg_database_size(datname)) FROM pg_database WHERE datname ~ '^(st|mg|md)' ORDER BY 1"
