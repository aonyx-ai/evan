#!/bin/bash
# PROTOTYPE for aonyx-ai/evan#99, never merged: measures what 100,000 appends
# write when the GIN index stays beside the table of tags.
#
#   ./write_cost.sh
#
# Each variant runs in a fresh copy of the state after VACUUM ANALYZE. One
# session inserts 100,000 events, each in a transaction of its own, as an
# append does. The output gives the time and the bytes of WAL.
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-read-99}
P() { "$D" exec -i "$C" psql -U postgres -X -q -At -v ON_ERROR_STOP=1 "$@"; }
run() {
  P -c "DROP DATABASE IF EXISTS wc" -c "CREATE DATABASE wc TEMPLATE st3 STRATEGY FILE_COPY"
  [ -n "$2" ] && P -d wc -c "$2"
  P -d wc <<SQL
SELECT pg_current_wal_lsn() AS a, clock_timestamp() AS t \gset
DO \$\$ BEGIN FOR n IN 500001..600000 LOOP PERFORM fill(n, n); COMMIT; END LOOP; END \$\$;
SELECT '$1: ' || round(extract(epoch FROM clock_timestamp() - :'t'::timestamptz)::numeric, 1) || ' s, '
    || pg_size_pretty(pg_wal_lsn_diff(pg_current_wal_lsn(), :'a')) || ' of WAL';
SQL
  P -c "DROP DATABASE wc"
}
run "GIN index only, as today" "DROP TRIGGER evan_events_record_tags ON evan_events"
run "table of tags only" "DROP INDEX evan_events_tags_idx"
run "GIN index and table of tags" ""
