#!/bin/bash
# PROTOTYPE for aonyx-ai/evan#101, never merged: builds the states for the
# form `pairs`. Each state is a copy of a state after a vacuum, st3 or md3,
# with the table of pairs.sql. A migration fills the table from the events,
# as it filled the table of tags in mg1.
#
#   ./pairs.sh && ./pairs.sh run
#
# pr1 is the first log with a table of pairs that never had an ANALYZE, pr2
# had an ANALYZE and no vacuum, and pr3 had a VACUUM ANALYZE. pq2 and pq3 are
# the same two states for the second log.
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-read-101}
P() { "$D" exec "$C" psql -U postgres -X -q -v ON_ERROR_STOP=1 "$@"; }
FILL="INSERT INTO evan_event_tag_pairs (tag_a, tag_b, kind, position) SELECT DISTINCT a.tag, b.tag, e.kind, e.position FROM evan_events e, unnest(e.tags) AS a(tag), unnest(e.tags) AS b(tag) WHERE a.tag < b.tag"
TRIGGER="CREATE TRIGGER evan_events_record_tag_pairs AFTER INSERT ON evan_events FOR EACH ROW EXECUTE FUNCTION evan_record_event_tag_pairs()"
if [ "${1:-build}" = run ]; then
  mkdir -p sum
  ./drive.sh pr1 p > sum/pr1.txt 2>&1 & ./drive.sh pr2 p > sum/pr2.txt 2>&1 & ./drive.sh pq2 q > sum/pq2.txt 2>&1 &
  ONE_COPY=1 ./drive.sh pr3 p > sum/pr3.txt 2>&1 & ONE_COPY=1 ./drive.sh pq3 q > sum/pq3.txt 2>&1 & wait
  exit 0
fi
"$D" cp pairs.sql "$C:/pairs.sql"
for pair in "pr1 st3" "pq2 md3"; do
  set -- $pair
  P -c "CREATE DATABASE $1 TEMPLATE $2 STRATEGY FILE_COPY"
  P -d "$1" -f /pairs.sql -c '\timing on' -c "$FILL" -c '\timing off' -c "$TRIGGER"
done
P -c "CREATE DATABASE pr2 TEMPLATE pr1 STRATEGY FILE_COPY" -c "CREATE DATABASE pr3 TEMPLATE pr1 STRATEGY FILE_COPY" -c "CREATE DATABASE pq3 TEMPLATE pq2 STRATEGY FILE_COPY"
P -d pr2 -c "ANALYZE evan_event_tag_pairs"
P -d pq2 -c "ANALYZE evan_event_tag_pairs"
P -d pr3 -c "VACUUM ANALYZE evan_event_tag_pairs"
P -d pq3 -c "VACUUM ANALYZE evan_event_tag_pairs"
for st in pr1 pq2; do
  P -At -d "$st" -c "SELECT '$st ' || c.relname || ' ' || pg_size_pretty(pg_relation_size(c.oid)) || ' rows ' || (SELECT count(*) FROM evan_event_tag_pairs) FROM pg_class c WHERE c.relname IN ('evan_event_tag_pairs', 'evan_event_tag_pairs_pkey', 'evan_event_tags', 'evan_event_tags_pkey', 'evan_events_tags_idx') ORDER BY 1"
done
