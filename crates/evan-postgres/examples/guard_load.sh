#!/usr/bin/env bash
# PROTOTYPE, never merged. Runs the load test of the ticket aonyx-ai/evan#91
# for the lock of today, for the reader prototype, and for the two guards,
# and writes each output to `guard_load/`.
#
# Start the database as `append_load.sh` describes, with the name in
# CONTAINER. TODAY is the load test of this branch, built against the crate
# of the branch `task/86-append-load-network`, as `watermark_load.sh`
# describes. That crate also needs the field `conditional` in
# `timings::AppendTimings`, which `guard.rs` sets for a conditional append.
# The first run must be a run of today, because it creates the template
# database with the tables of today.
#
#   CONTAINER=evan-load-91 TODAY=/tmp/today/target/release/examples/append_load \
#     crates/evan-postgres/examples/guard_load.sh capacity|target|overlap [round]
set -euo pipefail

container="${CONTAINER:-evan-load-91}"
today="${TODAY:?the load test of today}"
docker="${DOCKER:-docker}"
out="$(dirname "$0")/guard_load"
prototype=./target/release/examples/append_load
ip=$("$docker" inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$container")
export DATABASE_URL="postgres://postgres:postgres@$ip:5432/postgres"
mkdir -p "$out"

# The share of conditional appends: 25 of 85 in the mix of the target, and
# 60 of 85 in the opposite mix.
target_mix=0.2941
opposite_mix=0.7059

# Prints each other container that uses more than 15 % of a processor
others() {
  "$docker" stats --no-stream --format '{{.Name}} {{.CPUPerc}}' \
    | grep -v "^$container " | awk '$2+0 > 15' | tr '\n' ' '
}

# Waits until no other container is busy in two samples, for 10 minutes at
# most. Another load test on the same host changes the result.
quiet() {
  local calm=0
  for _ in $(seq 1 120); do
    if [ -z "$(others)" ]; then calm=$((calm + 1)); else calm=0; fi
    if [ "$calm" -ge 2 ]; then return 0; fi
    sleep 3
  done
  echo "the host did not become quiet" >&2
}

# Runs one case. A run counts as disturbed when another container was busy
# in one of its samples, or when the mean flush of the WAL took more than
# 4 ms. A disturbed run keeps its output as `<name>.disturbed-<attempt>.txt`,
# and the case runs again, three times at most.
run() {
  local name="$1" variant="$2"
  shift 2
  local bin="$prototype"
  if [ "$variant" = today ]; then bin="$today"; else export EVAN_GUARD="$variant"; fi
  for attempt in 1 2 3; do
    quiet
    echo "== $name, attempt $attempt" >&2
    : > "$out/$name.load"
    (while true; do sleep 8; others >> "$out/$name.load"; done) &
    local sampler=$!
    "$bin" "$@" > "$out/$name.txt"
    kill "$sampler" 2>/dev/null || true
    wait "$sampler" 2>/dev/null || true
    local busy flush
    busy="$(tr -s ' ' < "$out/$name.load")"
    echo "other containers above 15 % of a processor during the run: $busy" >> "$out/$name.txt"
    rm -f "$out/$name.load"
    flush="$(awk '/^wal flushes/ { print $5 }' "$out/$name.txt")"
    grep -E "^appends/s|^  all |^wal flushes|^other" "$out/$name.txt" >&2
    if [ -z "${busy// /}" ] && awk -v f="$flush" 'BEGIN { exit !(f < 4.0) }'; then
      return 0
    fi
    mv "$out/$name.txt" "$out/$name.disturbed-$attempt.txt"
  done
  echo "no quiet run of $name" >&2
}

round="${2:-1}"
case "$1" in
  capacity)
    for variant in today log shared tags; do
      run "capacity-target-mix-$variant-$round" "$variant" \
        --writers 50 --mode mixed --share "$target_mix" --delay-ms 2 --seconds 30 --warmup 10
      run "capacity-opposite-mix-$variant-$round" "$variant" \
        --writers 50 --mode mixed --share "$opposite_mix" --delay-ms 2 --seconds 30 --warmup 10
    done
    ;;
  target)
    for variant in today log shared tags; do
      run "target-target-mix-$variant-$round" "$variant" \
        --writers 50 --mode mixed --share "$target_mix" --rate 85 --delay-ms 2 --seconds 60 --warmup 10 --reader direct
      run "target-opposite-mix-$variant-$round" "$variant" \
        --writers 50 --mode mixed --share "$opposite_mix" --rate 85 --delay-ms 2 --seconds 60 --warmup 10 --reader direct
    done
    ;;
  overlap)
    # How many appends share a tag with the query of a conditional append.
    # The query selects a kind that no event has, so the read of the
    # selection costs the same in each case.
    export EVAN_LOAD_CONDITION=closed
    for accounts in ${ACCOUNTS_LIST:-1 10 100 10000}; do
      export EVAN_LOAD_ACCOUNTS="$accounts"
      for variant in tags shared; do
        if [ "$variant" = shared ] && [ "$accounts" != 1 ] && [ "$accounts" != 10000 ]; then continue; fi
        run "overlap-capacity-accounts$accounts-$variant-$round" "$variant" \
          --writers 50 --mode mixed --share "$target_mix" --delay-ms 2 --seconds 30 --warmup 10
        run "overlap-target-accounts$accounts-$variant-$round" "$variant" \
          --writers 50 --mode mixed --share "$target_mix" --rate 85 --delay-ms 2 --seconds 60 --warmup 10 --reader direct
      done
    done
    ;;
  smoke)
    run "smoke-$3" "$3" --writers 50 --mode mixed --share "$target_mix" --delay-ms 2 --seconds 5 --warmup 2
    ;;
esac
