#!/usr/bin/env bash
# Runs the load test of the appends for 1, 10, and 50 writers, without and
# with a condition, against the database in DATABASE_URL.
#
# Start the database as CI does, with the statistics that the test reads:
#
#   docker run -d --name evan-load -p 54377:5432 -e POSTGRES_PASSWORD=postgres \
#     postgres:19.0 -c max_connections=200 \
#     -c shared_preload_libraries=pg_stat_statements \
#     -c pg_stat_statements.track=all -c track_io_timing=on \
#     -c track_wal_io_timing=on
#
#   DATABASE_URL=postgres://postgres:postgres@localhost:54377/postgres \
#     crates/evan-postgres/examples/append_load.sh
#
# The runs of the target add a delay of 2 ms to each statement, with the mix
# of 25 conditional and 60 plain appends in each second. They connect to the
# address of the container and not to the forwarded port, because the port
# forwarding of Docker adds its own delay:
#
#   ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' evan-load)
#   export DATABASE_URL=postgres://postgres:postgres@$ip:5432/postgres
#   ./target/release/examples/append_load --writers 50 --mode mixed --delay-ms 2 --seconds 30 --warmup 10
#   ./target/release/examples/append_load --writers 50 --mode mixed --rate 85 --delay-ms 2 --seconds 60 --warmup 10
set -euo pipefail

seconds="${SECONDS_PER_RUN:-30}"
cargo build --release -p evan-postgres --example append_load
for mode in plain conditional; do
  for writers in 1 10 50; do
    ./target/release/examples/append_load --writers "$writers" --mode "$mode" --seconds "$seconds" --warmup 5
  done
done
