#!/usr/bin/env bash
# PROTOTYPE for aonyx-ai/evan#102, never merged: creates the template
# databases of the load test, one for each version of the tables.
#
#   CONTAINER=evan-load-102 ./templates.sh
#
# Run `append_load --template evan_load_template --seconds 1` first. It
# creates the base template with 500,000 events, the GIN index, and no table
# of tags.
#
#   evan_load_template_gin           the GIN index, as today
#   evan_load_template_tags          the table of tags, no GIN index
#   evan_load_template_both          the GIN index and the table of tags
#   evan_load_template_<v>_pending   the same, with PENDING more events after
#                                    the vacuum, so that the pending list of
#                                    the GIN index is almost full. Autovacuum
#                                    is off for evan_events in this template,
#                                    because it emptied the list within one
#                                    minute after the fill.
#   evan_load_template_<v>_x8        the same, with 8 more tags on each event
set -euo pipefail
D=${DOCKER:-docker}; C=${CONTAINER:-evan-load-102}
PENDING=${PENDING:-71000}; PENDING_X8=${PENDING_X8:-13000}
P() { "$D" exec -i "$C" psql -U postgres -X -q -At -v ON_ERROR_STOP=1 "$@"; }

tags_table() {
  P -d "$1" <<'SQL'
CREATE TABLE evan_event_tags (
    tag TEXT COLLATE "C" NOT NULL,
    kind TEXT COLLATE "C" NOT NULL,
    position BIGINT NOT NULL,
    PRIMARY KEY (tag, kind, position)
);
INSERT INTO evan_event_tags (tag, kind, position)
SELECT DISTINCT tag, kind, position FROM evan_events, unnest(tags) AS tag;
CREATE FUNCTION evan_record_event_tags() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO evan_event_tags (tag, kind, position)
    SELECT DISTINCT tag, NEW.kind, NEW.position FROM unnest(NEW.tags) AS tag;
    RETURN NULL;
END;
$$;
CREATE TRIGGER evan_events_record_tags AFTER INSERT ON evan_events
FOR EACH ROW EXECUTE FUNCTION evan_record_event_tags();
VACUUM ANALYZE evan_event_tags;
SQL
}

# fill <database> <first> <last> <extra tags>
fill() {
  P -d "$1" -v lo="$2" -v hi="$3" -v extra="$4" <<'SQL'
INSERT INTO evan_events (id, kind, tags, payload, metadata, recorded_at)
SELECT gen_random_uuid(), 'kind.' || (n % 8),
       ARRAY['account:' || (n % 10000), 'region:' || (n % 20)]
           || ARRAY(SELECT 'extra' || i || ':' || ((n * (i + 1)) % 1000)
                    FROM generate_series(1, :extra) AS i),
       convert_to(repeat('x', 256), 'UTF8'), '', now()
FROM generate_series(:lo, :hi) AS n ORDER BY n;
SQL
}

# variants <base template> <suffix> <extra tags> <pending events>
variants() {
  local base=$1 suffix=$2 extra=$3 pending=$4
  for v in gin tags both; do
    local name="evan_load_template_${v}${suffix}"
    P -c "DROP DATABASE IF EXISTS $name" -c "CREATE DATABASE $name TEMPLATE $base"
    [ "$v" != gin ] && tags_table "$name"
    [ "$v" = tags ] && P -d "$name" -c "DROP INDEX evan_events_tags_idx"
    P -d "$name" -c "CHECKPOINT"
    [ "$v" = tags ] && continue
    local full="${name}_pending"
    P -c "DROP DATABASE IF EXISTS $full" -c "CREATE DATABASE $full TEMPLATE $name"
    P -d "$full" -c "ALTER TABLE evan_events SET (autovacuum_enabled = false)"
    fill "$full" 500001 $((500000 + pending)) "$extra"
    P -d "$full" -c "CREATE EXTENSION IF NOT EXISTS pgstattuple" -c "CHECKPOINT" \
      -c "SELECT '$full: pending list ' || pending_pages || ' pages, ' || pending_tuples || ' events' FROM pgstatginindex('evan_events_tags_idx')"
  done
}

variants evan_load_template "" 0 "$PENDING"

P -c "DROP DATABASE IF EXISTS evan_load_x8" -c "CREATE DATABASE evan_load_x8 TEMPLATE evan_load_template"
P -d evan_load_x8 -c "TRUNCATE evan_events RESTART IDENTITY"
fill evan_load_x8 1 500000 8
P -d evan_load_x8 -c "VACUUM ANALYZE evan_events" -c "CHECKPOINT"
variants evan_load_x8 "_x8" 8 "$PENDING_X8"

P -c "SELECT datname || ' ' || pg_size_pretty(pg_database_size(datname)) FROM pg_database WHERE datname LIKE 'evan_load%' ORDER BY 1"
