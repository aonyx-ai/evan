#!/usr/bin/env bash
# PROTOTYPE, never merged. Runs the load test for the lock of today and for
# the prototype of the watermark, and writes each output to
# `watermark_load/`.
#
# Start the database as `append_load.sh` describes, with the name in
# CONTAINER. TODAY is the load test of this branch, built against the crate
# of the branch `task/86-append-load-network`:
#
#   git worktree add --detach /tmp/today origin/task/86-append-load-network
#   cp crates/evan-postgres/examples/append_load.rs /tmp/today/crates/evan-postgres/examples/
#   (cd /tmp/today && cargo build --release -p evan-postgres --example append_load)
#
#   CONTAINER=evan-load-82 TODAY=/tmp/today/target/release/examples/append_load \
#     crates/evan-postgres/examples/watermark_load.sh capacity|local|target|target-direct|target-delay5
set -euo pipefail

container="${CONTAINER:-evan-load-82}"
today="${TODAY:?the load test of today}"
docker="${DOCKER:-docker}"
out="$(dirname "$0")/watermark_load"
prototype=./target/release/examples/append_load
ip=$("$docker" inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$container")
export DATABASE_URL="postgres://postgres:postgres@$ip:5432/postgres"
mkdir -p "$out"

run() {
  local name="$1" variant="$2"
  shift 2
  local bin="$prototype"
  if [ "$variant" = today ]; then bin="$today"; fi
  echo "== $name" >&2
  # Another load test on the same host changes the result, so the output
  # records the processor load of each other container during the run.
  (sleep 25; "$docker" stats --no-stream --format '{{.Name}} {{.CPUPerc}}' \
    | grep -v "^$container " | awk '$2+0 > 5' | tr '\n' ' ' > "$out/$name.load") &
  "$bin" "$@" | tee "$out/$name.txt"
  wait
  echo "other containers above 5 % of a processor: $(cat "$out/$name.load")" | tee -a "$out/$name.txt"
  rm -f "$out/$name.load"
}

case "$1" in
  capacity)
    for round in 1 2; do
      for variant in today watermark; do
        run "capacity-delay2-mixed-$variant-$round" "$variant" \
          --writers 50 --mode mixed --delay-ms 2 --seconds 30 --warmup 10
      done
    done
    for variant in today watermark; do
      run "capacity-delay5-mixed-$variant" "$variant" \
        --writers 50 --mode mixed --delay-ms 5 --seconds 30 --warmup 10
      run "capacity-delay2-plain-$variant" "$variant" \
        --writers 50 --mode plain --delay-ms 2 --seconds 30 --warmup 10
    done
    ;;
  local)
    for variant in today watermark; do
      for writers in 1 10 50; do
        run "local-plain-$writers-$variant" "$variant" \
          --writers "$writers" --mode plain --seconds 30 --warmup 5
      done
    done
    ;;
  target)
    for round in 1 2; do
      for variant in today watermark; do
        run "target-delay2-$variant-proxy-$round" "$variant" \
          --writers 50 --mode mixed --rate 85 --delay-ms 2 --seconds 60 --warmup 10 --reader proxy
      done
    done
    ;;
  target-direct)
    for round in 1 2; do
      for variant in today watermark; do
        run "target-delay2-$variant-direct-$round" "$variant" \
          --writers 50 --mode mixed --rate 85 --delay-ms 2 --seconds 60 --warmup 10 --reader direct
      done
    done
    ;;
  target-delay5)
    for variant in today watermark; do
      for reader in proxy direct; do
        run "target-delay5-rate50-$variant-$reader" "$variant" \
          --writers 50 --mode mixed --rate 50 --delay-ms 5 --seconds 60 --warmup 10 --reader "$reader"
      done
    done
    run "target-delay5-rate85-watermark-direct" watermark \
      --writers 50 --mode mixed --rate 85 --delay-ms 5 --seconds 60 --warmup 10 --reader direct
    ;;
  target-delay5-direct)
    for variant in today watermark; do
      run "target-delay5-rate50-$variant-direct" "$variant" \
        --writers 50 --mode mixed --rate 50 --delay-ms 5 --seconds 60 --warmup 10 --reader direct
    done
    run "target-delay5-rate85-watermark-direct" watermark \
      --writers 50 --mode mixed --rate 85 --delay-ms 5 --seconds 60 --warmup 10 --reader direct
    ;;
esac
