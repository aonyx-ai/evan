#!/usr/bin/env bash
# PROTOTYPE, never merged. Runs the load test for the append of today and for
# the variants of `one_statement.rs`, and writes each output to
# `one_statement_load/`.
#
# Start the database as `append_load.sh` describes, with the name in
# CONTAINER and the forwarded port in PORT. Then run a part of the matrix:
#
#   CONTAINER=evan-load-81 PORT=54381 \
#     crates/evan-postgres/examples/one_statement_load.sh local|capacity|capacity-again|target|target-again|target-third
set -euo pipefail

container="${CONTAINER:-evan-load-81}"
port="${PORT:-54381}"
out="$(dirname "$0")/one_statement_load"
bin=./target/release/examples/append_load
ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$container")
local_url="postgres://postgres:postgres@localhost:$port/postgres"
direct_url="postgres://postgres:postgres@$ip:5432/postgres"
mkdir -p "$out"
cargo build --release -p evan-postgres --example append_load

run() {
  local name="$1" variant="$2" url="$3"
  shift 3
  echo "== $name" >&2
  # Another load test on the same host changes the result, so the output
  # records the processor load of each other container during the run.
  (sleep 25; docker stats --no-stream --format '{{.Name}} {{.CPUPerc}}' \
    | grep -v "^$container " | awk '$2+0 > 5' | tr '\n' ' ' > "$out/$name.load") &
  EVAN_APPEND="$variant" DATABASE_URL="$url" "$bin" "$@" | tee "$out/$name.txt"
  wait
  echo "other containers above 5 % of a processor: $(cat "$out/$name.load")" | tee -a "$out/$name.txt"
  rm -f "$out/$name.load"
}

case "$1" in
  local)
    for variant in today string function; do
      for mode in plain conditional; do
        for writers in 1 10 50; do
          run "local-$mode-$writers-$variant" "$variant" "$local_url" \
            --writers "$writers" --mode "$mode" --seconds 30 --warmup 5
        done
      done
    done
    ;;
  capacity)
    for delay in 2 5; do
      for variant in today string function; do
        for round in 1 2; do
          run "capacity-delay$delay-$variant-$round" "$variant" "$direct_url" \
            --writers 50 --mode mixed --delay-ms "$delay" --seconds 30 --warmup 10
        done
      done
    done
    ;;
  capacity-again)
    for round in 3 4 5; do
      for variant in today string function; do
        run "capacity-delay2-$variant-$round" "$variant" "$direct_url" \
          --writers 50 --mode mixed --delay-ms 2 --seconds 30 --warmup 10
      done
    done
    ;;
  target-again)
    for round in 2 3; do
      for variant in today string; do
        run "target-delay2-$variant-$round" "$variant" "$direct_url" \
          --writers 50 --mode mixed --rate 85 --delay-ms 2 --seconds 60 --warmup 10
      done
    done
    ;;
  target-third)
    for variant in today string function; do
      run "target-delay2-$variant-4" "$variant" "$direct_url" \
        --writers 50 --mode mixed --rate 85 --delay-ms 2 --seconds 60 --warmup 10
    done
    ;;
  target)
    for variant in today string function; do
      run "target-delay2-$variant" "$variant" "$direct_url" \
        --writers 50 --mode mixed --rate 85 --delay-ms 2 --seconds 60 --warmup 10
    done
    for variant in string function; do
      run "target-delay5-$variant" "$variant" "$direct_url" \
        --writers 50 --mode mixed --rate 85 --delay-ms 5 --seconds 60 --warmup 10
    done
    ;;
esac
