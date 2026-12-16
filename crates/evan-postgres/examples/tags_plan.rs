//! PROTOTYPE for aonyx-ai/evan#83: the plans of the read of a selection and
//! of the condition of its append, for four queries and for a number of
//! events that other writers record between the read and the append
//!
//! The example uses only the public API, so it runs on `main` (GIN index) and
//! on the prototype (table of tags) without a change. The server must load
//! `auto_explain`, and the plans go into its log:
//!
//! ```text
//! docker run -d --name evan-load-83 -p 54383:5432 -e POSTGRES_PASSWORD=postgres \
//!   postgres:19.0 -c max_connections=200 \
//!   -c shared_preload_libraries=pg_stat_statements,auto_explain
//!
//! DATABASE_URL=postgres://postgres:postgres@localhost:54383/postgres \
//!   cargo run --release -p evan-postgres --example tags_plan -- \
//!   --label tags --plan-cache-mode auto
//! docker logs evan-load-83 2>&1 | tags_plan.py
//! ```
//!
//! The template holds `--events` events after a `VACUUM ANALYZE`, and then
//! 20,000 more events without a vacuum, so that a GIN index holds a pending
//! list as in production. Each event has the kind `kind.<n mod 8>`, the tags
//! `account:<n mod 10000>`, `region:<n mod 20>`, and `all`, and a payload of
//! 256 bytes. Autovacuum is off for `evan_events`.
#![allow(clippy::print_stdout, clippy::expect_used, clippy::unwrap_used, missing_docs)]
#![allow(clippy::missing_docs_in_private_items, clippy::missing_panics_doc)]

use std::time::Instant;

use evan::{AppendOutcome, Event, Kind, Log, Query, QueryItem, Tag};
use evan_postgres::Store;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool};

const PAYLOAD_BYTES: i32 = 256;
const REPEATS_AT_TOP: usize = 8;
const AFTER: [i64; 4] = [1_000, 10_000, 100_000, 0];

struct Args {
    label: String,
    plan_cache_mode: String,
    events: i64,
}

fn args() -> Args {
    let mut args = Args {
        label: "run".into(),
        plan_cache_mode: "auto".into(),
        events: 500_000,
    };
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let value = iter.next().expect("each flag needs a value");
        match flag.as_str() {
            "--label" => args.label = value,
            "--plan-cache-mode" => args.plan_cache_mode = value,
            "--events" => args.events = value.parse().expect("--events"),
            other => panic!("unknown flag {other}"),
        }
    }
    args
}

fn url_of(admin: &str, database: &str) -> String {
    let (base, _) = admin.rsplit_once('/').expect("the URL needs a database");
    format!("{base}/{database}")
}

async fn seed(pool: &PgPool, from: i64, to: i64, kind: &str, account_prefix: &str) {
    sqlx::query(
        "INSERT INTO evan_events (id, kind, tags, payload, metadata, recorded_at)
         SELECT gen_random_uuid(),
                CASE WHEN $3 = '' THEN 'kind.' || (n % 8) ELSE $3 END,
                ARRAY['account:' || $4 || (n % 10000), 'region:' || (n % 20), 'all'],
                convert_to(repeat('x', $5), 'UTF8'),
                '',
                now()
         FROM generate_series($1, $2) AS n",
    )
    .bind(from)
    .bind(to)
    .bind(kind)
    .bind(account_prefix)
    .bind(PAYLOAD_BYTES)
    .execute(pool)
    .await
    .expect("seed");
}

async fn prepare(admin: &str, template: &str, database: &str, events: i64) {
    let mut connection = PgConnection::connect(admin).await.expect("connect");
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(template)
            .fetch_one(&mut connection)
            .await
            .expect("check template");
    if !exists {
        println!("seeding {template} with {events} events");
        let started = Instant::now();
        sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {template}")))
            .execute(&mut connection)
            .await
            .expect("create template");
        let pool = PgPool::connect(&url_of(admin, template)).await.expect("connect template");
        evan_postgres::migrate(&pool).await.expect("migrate");
        sqlx::raw_sql("ALTER TABLE evan_events SET (autovacuum_enabled = false)")
            .execute(&pool)
            .await
            .expect("autovacuum");
        seed(&pool, 1, events, "", "").await;
        sqlx::raw_sql("VACUUM ANALYZE")
            .execute(&pool)
            .await
            .expect("vacuum");
        seed(&pool, events + 1, events + 20_000, "", "").await;
        pool.close().await;
        println!("seeded in {:.1} s", started.elapsed().as_secs_f64());
    }
    sqlx::raw_sql(AssertSqlSafe(format!("DROP DATABASE IF EXISTS {database} WITH (FORCE)")))
        .execute(&mut connection)
        .await
        .expect("drop");
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {database} TEMPLATE {template}")))
        .execute(&mut connection)
        .await
        .expect("copy template");
    connection.close().await.expect("close");
}

fn item(kinds: &[&str], tags: &[&str]) -> QueryItem {
    QueryItem::builder()
        .kinds(kinds.iter().map(|kind| Kind::new(*kind)))
        .tags(tags.iter().map(|tag| Tag::new(*tag)))
        .build()
}

fn queries() -> Vec<(&'static str, Query)> {
    let kinds = ["kind.0", "kind.1"];
    vec![
        ("no-match", Query::any_of([item(&kinds, &["account:none"])])),
        ("every-event", Query::any_of([item(&kinds, &["all"])])),
        ("two-tags", Query::any_of([item(&kinds, &["account:42", "region:2"])])),
        ("kinds-only", Query::any_of([item(&["kind.0"], &[])])),
    ]
}

async fn mark(pool: &PgPool, text: &str) {
    sqlx::raw_sql(AssertSqlSafe(format!("SELECT 'evan-plan {text}'::text")))
        .execute(pool)
        .await
        .expect("mark");
}

#[tokio::main]
async fn main() {
    let args = args();
    let admin = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let database = format!("evan_plan_{}", args.label);
    let template = format!("{database}_template");
    prepare(&admin, &template, &database, args.events).await;

    let options: PgConnectOptions = url_of(&admin, &database).parse().expect("url");
    let options = options.options([
        ("plan_cache_mode", args.plan_cache_mode.as_str()),
        ("auto_explain.log_min_duration", "0"),
        ("auto_explain.log_analyze", "on"),
        ("auto_explain.log_buffers", "on"),
        ("auto_explain.log_format", "json"),
    ]);
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("connect");
    let log = Log::new(Store::new(pool.clone()));
    let mut filler = args.events + 20_000;

    for (name, query) in queries() {
        let mut runs: Vec<i64> = vec![0; REPEATS_AT_TOP];
        runs.extend(AFTER);
        for (run, after) in runs.into_iter().enumerate() {
            let scenario = format!("{} {} {name} {after} {run}", args.label, args.plan_cache_mode);
            mark(&pool, &format!("{scenario} select")).await;
            let started = Instant::now();
            let selection = log.select(&query).await.expect("select");
            let selected = started.elapsed();
            if after > 0 {
                seed(&pool, filler + 1, filler + after, "kind.7", "filler-").await;
                filler += after;
            }
            mark(&pool, &format!("{scenario} append")).await;
            let started = Instant::now();
            let outcome = selection
                .append(
                    Event::builder()
                        .kind("kind.6")
                        .tags([Tag::new(format!("account:appended-{run}"))])
                        .payload(vec![b'x'; 256])
                        .build(),
                )
                .await
                .expect("append");
            let appended = started.elapsed();
            assert_eq!(outcome, AppendOutcome::Recorded, "{scenario}");
            println!(
                "{scenario:<40} select {:7.3} ms  append {:7.3} ms",
                selected.as_secs_f64() * 1000.0,
                appended.as_secs_f64() * 1000.0
            );
        }
    }
    mark(&pool, "end").await;
}
