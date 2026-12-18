#!/usr/bin/env bash
# PROTOTYPE for aonyx-ai/evan#102, never merged: runs the load test of the
# appends with each version of the tables, and writes one file for each run
# into `results`.
#
#   cargo build --release -p evan-postgres --example append_load
#   ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' evan-load-102)
#   DATABASE_URL=postgres://postgres:postgres@$ip:5432/postgres ./run.sh
#
# The versions run one after the other in each round, so that a change of the
# load of the host reaches each version. Each run waits until no other
# container is busy. Each file ends with the other containers that were busy
# during its run, and such a run is repeated. ONLY=<prefix> runs only the runs
# whose names start with the prefix.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin=${BIN:-$here/../../../../target/release/examples/append_load}
out=$here/results
mkdir -p "$out"
docker=${DOCKER:-docker}; container=${CONTAINER:-evan-load-102}
# Lists each other container that uses more than 15 % of a processor
others() {
  "$docker" stats --no-stream --format '{{.Name}} {{.CPUPerc}}' \
    | awk -v own="$container" '$1 != own && $2 + 0 > 15 { printf "%s %s  ", $1, $2 }'
}
# Waits until no other container is busy in six samples in sequence, for at
# most QUIET_WAIT seconds
wait_quiet() {
  local quiet=0 deadline=$(( $(date +%s) + ${QUIET_WAIT:-1800} ))
  while [ "$quiet" -lt 6 ]; do
    [ "$(date +%s)" -ge "$deadline" ] && return 1
    if [ -z "$(others)" ]; then quiet=$((quiet + 1)); else quiet=0; fi
    sleep 3
  done
}
# Tells if another container was busy during the run, or if a flush of the
# WAL took more than FLUSH_LIMIT ms as the mean
disturbed() {
  grep -q 'other containers.*%' "$1" && return 0
  awk -v limit="${FLUSH_LIMIT:-5}" '/^wal flushes/ { if ($5 + 0 > limit) found = 1 } END { exit !found }' "$1"
}
# Runs the load test, and repeats a disturbed run at most two times. The file
# of a disturbed run gets the suffix `.disturbed-<attempt>`.
run() {
  local name=$1; shift
  case "$name" in "${ONLY:-}"*) ;; *) return ;; esac
  for attempt in 1 2 3; do
    wait_quiet || { echo "$(date +%H:%M:%S) $name: the host was not quiet, stop"; exit 1; }
    echo "$(date +%H:%M:%S) $name, attempt $attempt"
    : > "$out/$name.others"
    (for at in 15 30 45; do sleep 15; echo "other containers at $at s: $(others)" >> "$out/$name.others"; done) &
    local sampler=$!
    "$bin" --writers 50 --mode mixed --warmup 10 "$@" > "$out/$name.txt" 2>&1 || echo "FAILED $name"
    kill "$sampler" 2>/dev/null; wait "$sampler" 2>/dev/null
    cat "$out/$name.others" >> "$out/$name.txt"; rm -f "$out/$name.others"
    disturbed "$out/$name.txt" || return 0
    cp "$out/$name.txt" "$out/$name.disturbed-$attempt"
  done
  echo "$(date +%H:%M:%S) $name: no quiet run"
}

for round in 1 2 3; do
  for v in gin tags both; do
    run "capacity-$v-$round" --tables "$v" --delay-ms 2 --seconds 30
  done
done
for round in 1 2; do
  for v in gin tags both; do
    run "target-$v-$round" --tables "$v" --delay-ms 2 --rate 85 --seconds 60
  done
done
for round in 1 2; do
  for v in gin both; do
    run "flush-$v-$round" --tables "$v" --template "evan_load_template_${v}_pending" \
      --delay-ms 2 --rate 85 --seconds 60
  done
done
for round in 1 2; do
  for v in gin tags both; do
    run "nodelay-$v-$round" --tables "$v" --seconds 30
  done
done
for round in 1 2; do
  for v in gin tags both; do
    run "x8-capacity-$v-$round" --tables "$v" --template "evan_load_template_${v}_x8" \
      --extra-tags 8 --delay-ms 2 --seconds 30
  done
done
for v in gin tags both; do
  run "x8-target-$v-1" --tables "$v" --template "evan_load_template_${v}_x8" \
    --extra-tags 8 --delay-ms 2 --rate 85 --seconds 60
done
for v in gin both; do
  run "x8-flush-$v-1" --tables "$v" --template "evan_load_template_${v}_x8_pending" \
    --extra-tags 8 --delay-ms 2 --rate 85 --seconds 60
done
# One writer without a delay. The time of the insert on the server and the
# WAL of an append do not depend on the load of the host as much as the rate.
for round in 1 2; do
  for v in gin tags both; do
    run "server-$v-$round" --tables "$v" --writers 1 --seconds 20 --warmup 3
    run "server-x8-$v-$round" --tables "$v" --template "evan_load_template_${v}_x8" \
      --extra-tags 8 --writers 1 --seconds 20 --warmup 3
  done
done
for v in gin both; do
  run "serverflush-$v-1" --tables "$v" --template "evan_load_template_${v}_pending" \
    --writers 1 --mode plain --seconds 90 --warmup 0
  run "serverflush-x8-$v-1" --tables "$v" --template "evan_load_template_${v}_x8_pending" \
    --extra-tags 8 --writers 1 --mode plain --seconds 90 --warmup 0
done
echo "$(date +%H:%M:%S) done"
