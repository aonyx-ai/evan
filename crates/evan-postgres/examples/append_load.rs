//! A load test of the appends of `evan-postgres`
//!
//! Run it with:
//!
//! ```text
//! DATABASE_URL=postgres://postgres:postgres@localhost:54377/postgres \
//!   cargo run --release -p evan-postgres --example append_load -- \
//!   --writers 10 --mode plain --seconds 30
//! ```
//!
//! The first run creates the database `evan_load_template` and fills it with
//! `--events` events. Each run copies it into `evan_load`, so that each run
//! starts from the same log. `--mode plain` appends without a condition.
//! `--mode conditional` selects the events of one tag and appends through
//! the selection, as a decision does.
#![allow(clippy::print_stdout, clippy::expect_used, clippy::unwrap_used, missing_docs)]
#![allow(clippy::missing_docs_in_private_items, clippy::missing_panics_doc)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use evan::{AppendOutcome, Event, Kind, Log, Query, QueryItem, Tag};
use evan_postgres::Store;
use evan_postgres::timings::{self, AppendTimings};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool};

const TEMPLATE: &str = "evan_load_tags_template";
const DATABASE: &str = "evan_load_tags";
const ACCOUNTS: u64 = 10_000;
const REGIONS: u64 = 20;
const KINDS: u64 = 8;
const PAYLOAD_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Plain,
    Conditional,
}

#[derive(Debug)]
struct Args {
    writers: usize,
    mode: Mode,
    seconds: u64,
    warmup: u64,
    events: u64,
}

fn args() -> Args {
    let mut args = Args {
        writers: 1,
        mode: Mode::Plain,
        seconds: 30,
        warmup: 5,
        events: 500_000,
    };
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let value = iter.next().expect("each flag needs a value");
        match flag.as_str() {
            "--writers" => args.writers = value.parse().expect("--writers"),
            "--seconds" => args.seconds = value.parse().expect("--seconds"),
            "--warmup" => args.warmup = value.parse().expect("--warmup"),
            "--events" => args.events = value.parse().expect("--events"),
            "--mode" => {
                args.mode = match value.as_str() {
                    "plain" => Mode::Plain,
                    "conditional" => Mode::Conditional,
                    other => panic!("unknown mode {other}"),
                }
            }
            other => panic!("unknown flag {other}"),
        }
    }
    args
}

fn url_of(admin: &str, database: &str) -> String {
    let (base, _) = admin.rsplit_once('/').expect("the URL needs a database");
    format!("{base}/{database}")
}

async fn prepare(admin: &str, events: u64) {
    let mut connection = PgConnection::connect(admin).await.expect("connect");
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(TEMPLATE)
            .fetch_one(&mut connection)
            .await
            .expect("check template");
    if !exists {
        println!("seeding {TEMPLATE} with {events} events");
        let started = Instant::now();
        sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {TEMPLATE}")))
            .execute(&mut connection)
            .await
            .expect("create template");
        let pool = PgPool::connect(&url_of(admin, TEMPLATE)).await.expect("connect template");
        evan_postgres::migrate(&pool).await.expect("migrate");
        sqlx::query(
            "INSERT INTO evan_events (id, kind, tags, payload, metadata, recorded_at)
             SELECT gen_random_uuid(),
                    'kind.' || (n % $2),
                    ARRAY['account:' || (n % $3), 'region:' || (n % $4)],
                    convert_to(repeat('x', $5), 'UTF8'),
                    '',
                    now() - make_interval(secs => ($1 - n))
             FROM generate_series(1, $1) AS n",
        )
        .bind(i64::try_from(events).unwrap())
        .bind(i64::try_from(KINDS).unwrap())
        .bind(i64::try_from(ACCOUNTS).unwrap())
        .bind(i64::try_from(REGIONS).unwrap())
        .bind(i32::try_from(PAYLOAD_BYTES).unwrap())
        .execute(&pool)
        .await
        .expect("seed");
        sqlx::raw_sql("VACUUM ANALYZE evan_events")
            .execute(&pool)
            .await
            .expect("vacuum");
        pool.close().await;
        println!("seeded in {:.1} s", started.elapsed().as_secs_f64());
    }

    sqlx::raw_sql(AssertSqlSafe(format!("DROP DATABASE IF EXISTS {DATABASE} WITH (FORCE)")))
        .execute(&mut connection)
        .await
        .expect("drop");
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {DATABASE} TEMPLATE {TEMPLATE}")))
        .execute(&mut connection)
        .await
        .expect("copy template");
    connection.close().await.expect("close");
}

fn event(kind: u64, account: u64, region: u64) -> Event {
    Event::builder()
        .kind(format!("kind.{kind}"))
        .tags([
            Tag::new(format!("account:{account}")),
            Tag::new(format!("region:{region}")),
        ])
        .payload(vec![b'x'; PAYLOAD_BYTES])
        .build()
}

fn query(account: u64) -> Query {
    Query::any_of([QueryItem::builder()
        .kinds([Kind::new("kind.0"), Kind::new("kind.1")])
        .tags([Tag::new(format!("account:{account}"))])
        .build()])
}

#[derive(Debug, Default)]
struct WriterResult {
    appends: Vec<Duration>,
    selects: Vec<Duration>,
    outdated: u64,
}

async fn writer(
    log: Log,
    mode: Mode,
    index: u64,
    measure_from: Instant,
    until: Instant,
    seq: Arc<AtomicU64>,
) -> WriterResult {
    let mut result = WriterResult::default();
    let mut state = index.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    while Instant::now() < until {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let account = state % ACCOUNTS;
        let region = (state >> 20) % REGIONS;
        let n = seq.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        match mode {
            Mode::Plain => {
                log.append(event(n % KINDS, account, region))
                    .await
                    .expect("append");
                if started >= measure_from {
                    result.appends.push(started.elapsed());
                }
            }
            Mode::Conditional => {
                let selection = log.select(&query(account)).await.expect("select");
                let selected = Instant::now();
                let outcome = selection
                    .append(event(0, account, region))
                    .await
                    .expect("append");
                if started >= measure_from {
                    result.selects.push(selected - started);
                    result.appends.push(selected.elapsed());
                    if outcome == AppendOutcome::SelectionOutdated {
                        result.outdated += 1;
                    }
                }
            }
        }
    }
    result
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn percentiles(mut values: Vec<Duration>) -> String {
    if values.is_empty() {
        return "-".into();
    }
    values.sort_unstable();
    let at = |p: f64| {
        let index = ((values.len() as f64 - 1.0) * p).round() as usize;
        ms(values[index])
    };
    let mean = values.iter().sum::<Duration>() / u32::try_from(values.len()).unwrap();
    format!(
        "mean {:7.3}  p50 {:7.3}  p95 {:7.3}  p99 {:7.3}",
        ms(mean),
        at(0.5),
        at(0.95),
        at(0.99)
    )
}

fn column(samples: &[AppendTimings], pick: fn(&AppendTimings) -> Duration) -> Vec<Duration> {
    samples.iter().map(pick).collect()
}

#[tokio::main]
async fn main() {
    let args = args();
    let admin = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    prepare(&admin, args.events).await;

    let url = url_of(&admin, DATABASE);
    let pool = PgPoolOptions::new()
        .max_connections(u32::try_from(args.writers).unwrap() + 2)
        .min_connections(u32::try_from(args.writers).unwrap())
        .connect(&url)
        .await
        .expect("connect");
    let log = Log::new(Store::new(pool.clone()));
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM evan_events")
        .fetch_one(&pool)
        .await
        .expect("count");
    sqlx::raw_sql("CREATE EXTENSION IF NOT EXISTS pg_stat_statements")
        .execute(&pool)
        .await
        .expect("extension");

    let start = Instant::now();
    let measure_from = start + Duration::from_secs(args.warmup);
    let until = measure_from + Duration::from_secs(args.seconds);
    let seq = Arc::new(AtomicU64::new(0));
    let handles: Vec<_> = (0..args.writers)
        .map(|index| {
            tokio::spawn(writer(
                log.clone(),
                args.mode,
                index as u64 + 1,
                measure_from,
                until,
                Arc::clone(&seq),
            ))
        })
        .collect();

    tokio::time::sleep_until(measure_from.into()).await;
    let _ = timings::take();
    sqlx::query("SELECT pg_stat_statements_reset()")
        .execute(&pool)
        .await
        .expect("reset");
    sqlx::query("SELECT pg_stat_reset_shared('io')")
        .execute(&pool)
        .await
        .expect("reset io");
    sqlx::query("SELECT pg_stat_reset_shared('wal')")
        .execute(&pool)
        .await
        .expect("reset wal");

    let mut appends = Vec::new();
    let mut selects = Vec::new();
    let mut outdated = 0;
    for handle in handles {
        let result = handle.await.expect("writer");
        appends.extend(result.appends);
        selects.extend(result.selects);
        outdated += result.outdated;
    }
    let samples = timings::take();
    let elapsed = Duration::from_secs(args.seconds);

    let held: Duration = samples.iter().map(|sample| sample.held).sum();
    println!();
    println!(
        "writers {}  mode {:?}  log {} events  window {} s",
        args.writers, args.mode, before, args.seconds
    );
    println!(
        "appends/s {:9.1}  appends {}  outdated {}  lock busy {:5.1} %",
        appends.len() as f64 / args.seconds as f64,
        appends.len(),
        outdated,
        100.0 * held.as_secs_f64() / elapsed.as_secs_f64()
    );
    println!("client, ms");
    println!("  append  {}", percentiles(appends));
    if args.mode == Mode::Conditional {
        println!("  select  {}", percentiles(selects));
    }
    println!("  begin   {}", percentiles(column(&samples, |s| s.begin)));
    println!("  lock    {}", percentiles(column(&samples, |s| s.lock)));
    println!("  insert  {}", percentiles(column(&samples, |s| s.insert)));
    if samples.iter().any(|s| !s.exists.is_zero()) {
        println!("  exists  {}", percentiles(column(&samples, |s| s.exists)));
    }
    println!("  commit  {}", percentiles(column(&samples, |s| s.commit)));
    println!("  held    {}", percentiles(column(&samples, |s| s.held)));

    let rows: Vec<(String, i64, f64, f64)> = sqlx::query_as(
        "SELECT left(regexp_replace(query, '\\s+', ' ', 'g'), 70), calls,
                mean_exec_time, max_exec_time
         FROM pg_stat_statements
         WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database())
           AND calls > 100
         ORDER BY total_exec_time DESC
         LIMIT 8",
    )
    .fetch_all(&pool)
    .await
    .expect("statements");
    let (fsyncs, fsync_time): (i64, f64) = sqlx::query_as(
        "SELECT COALESCE(sum(fsyncs), 0)::bigint, COALESCE(sum(fsync_time), 0)::float8
         FROM pg_stat_io WHERE object = 'wal' AND context = 'normal'",
    )
    .fetch_one(&pool)
    .await
    .expect("wal");
    println!(
        "wal flushes {fsyncs}  mean {:.3} ms  appends per flush {:.2}",
        fsync_time / fsyncs.max(1) as f64,
        samples.len() as f64 / fsyncs.max(1) as f64
    );
    let (records, images, bytes): (i64, i64, f64) =
        sqlx::query_as("SELECT wal_records, wal_fpi, wal_bytes::float8 FROM pg_stat_wal")
            .fetch_one(&pool)
            .await
            .expect("wal bytes");
    let count = samples.len().max(1) as f64;
    println!(
        "wal per append: records {:.2}  full page images {:.2}  bytes {:.0}",
        records as f64 / count,
        images as f64 / count,
        bytes / count
    );
    println!("server, ms (pg_stat_statements)");
    for (query, calls, mean, max) in rows {
        println!("  mean {mean:7.3}  max {max:8.3}  calls {calls:7}  {query}");
    }
}
