//! Logs the plan of each conditional append of `evan-postgres` on one
//! connection
//!
//! The example answers whether PostgreSQL changes to a generic plan for the
//! condition of an append, and whether that plan reads the whole table. It
//! follows the steps to reproduce of aonyx-ai/tori#892:
//!
//! 1. It fills `evan_events` with `--events` events with three tags each,
//!    where one tag is unique for each event, and runs `VACUUM ANALYZE`.
//! 2. It inserts `--pending` more events and runs no vacuum, so that
//!    `evan_events_tags_idx` holds a pending list.
//! 3. It selects one kind and a tag that no event has, and appends through
//!    the selection, `--runs` times on one connection. Each run uses a new
//!    tag, as a new delivery does.
//!
//! The connection loads `auto_explain`, which writes the plan of each
//! statement with `ANALYZE` and `BUFFERS` into the log of the server. Each
//! run first writes the line `evan-plan run <n>` into the same log.
//!
//! Run it as a superuser, because `LOAD` needs one:
//!
//! ```text
//! DATABASE_URL='postgres://postgres@localhost/postgres?host=/tmp/claude/pg78&port=54378' \
//!   cargo run --release -p evan-postgres --example append_plan -- --runs 10
//! ```
//!
//! `--plan-cache-mode force_generic_plan` shows the generic plan that
//! PostgreSQL would use if it changed to one.
#![allow(
    clippy::print_stdout,
    clippy::expect_used,
    clippy::unwrap_used,
    missing_docs
)]
#![allow(clippy::missing_docs_in_private_items, clippy::missing_panics_doc)]

use evan::{AppendOutcome, Event, Kind, Log, Query, QueryItem, Tag};
use evan_postgres::Store;
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, Connection, Executor, PgConnection, PgPool};

const DATABASE: &str = "evan_plan";
const KIND: &str = "github.delivery_received";

#[derive(Debug)]
struct Args {
    events: i64,
    pending: i64,
    runs: u32,
    plan_cache_mode: String,
}

fn args() -> Args {
    let mut args = Args {
        events: 300_000,
        pending: 20_000,
        runs: 10,
        plan_cache_mode: "auto".to_owned(),
    };
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let value = iter.next().expect("each flag needs a value");
        match flag.as_str() {
            "--events" => args.events = value.parse().expect("--events"),
            "--pending" => args.pending = value.parse().expect("--pending"),
            "--runs" => args.runs = value.parse().expect("--runs"),
            "--plan-cache-mode" => args.plan_cache_mode = value,
            other => panic!("unknown flag {other}"),
        }
    }
    args
}

fn url_of(admin: &str, database: &str) -> String {
    let (url, options) = admin
        .split_once('?')
        .map_or((admin, String::new()), |(url, options)| {
            (url, format!("?{options}"))
        });
    let (base, _) = url.rsplit_once('/').expect("the URL needs a database");
    format!("{base}/{database}{options}")
}

const INSERT_EVENTS: &str = "
    INSERT INTO evan_events (id, kind, tags, payload, metadata, recorded_at)
    SELECT gen_random_uuid(),
           $3,
           ARRAY['delivery:' || n, 'repository:' || (n % 100), 'installation:' || (n % 10)],
           convert_to(repeat('x', 256), 'UTF8'),
           '',
           now()
    FROM generate_series($1, $2) AS n";

async fn prepare(admin: &str, args: &Args) -> PgPool {
    let mut connection = PgConnection::connect(admin).await.expect("connect");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS {DATABASE} WITH (FORCE)"
    )))
    .execute(&mut connection)
    .await
    .expect("drop");
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {DATABASE}")))
        .execute(&mut connection)
        .await
        .expect("create");
    connection.close().await.expect("close");

    let pool = PgPool::connect(&url_of(admin, DATABASE))
        .await
        .expect("connect");
    evan_postgres::migrate(&pool).await.expect("migrate");
    sqlx::raw_sql(
        "ALTER TABLE evan_events SET (autovacuum_enabled = false);
         CREATE EXTENSION IF NOT EXISTS pgstattuple;",
    )
    .execute(&pool)
    .await
    .expect("setup");

    sqlx::query(INSERT_EVENTS)
        .bind(1_i64)
        .bind(args.events)
        .bind(KIND)
        .execute(&pool)
        .await
        .expect("seed");
    sqlx::raw_sql("VACUUM ANALYZE evan_events")
        .execute(&pool)
        .await
        .expect("vacuum");
    sqlx::query(INSERT_EVENTS)
        .bind(args.events + 1)
        .bind(args.events + args.pending)
        .bind(KIND)
        .execute(&pool)
        .await
        .expect("pending");

    pool
}

async fn report_table(pool: &PgPool, label: &str) {
    let (rows, pages, pending): (i64, i64, i32) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM evan_events),
                pg_relation_size('evan_events') / current_setting('block_size')::bigint,
                (SELECT pending_pages FROM pgstatginindex('evan_events_tags_idx'))",
    )
    .fetch_one(pool)
    .await
    .expect("report");
    println!("{label}: {rows} events on {pages} pages, {pending} pending pages in the tag index");
}

fn event(tag: &str) -> Event {
    Event::builder()
        .kind(KIND)
        .tags([
            Tag::new(tag),
            Tag::new("repository:7"),
            Tag::new("installation:3"),
        ])
        .payload(vec![b'x'; 256])
        .build()
}

fn query(tag: &str) -> Query {
    Query::any_of([QueryItem::builder()
        .kinds([Kind::new(KIND)])
        .tags([Tag::new(tag)])
        .build()])
}

#[tokio::main]
async fn main() {
    let args = args();
    let admin = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let setup = prepare(&admin, &args).await;
    report_table(&setup, "before the runs").await;

    let session = format!(
        "LOAD 'auto_explain';
         SET auto_explain.log_min_duration = 0;
         SET auto_explain.log_analyze = on;
         SET auto_explain.log_buffers = on;
         SET auto_explain.log_timing = on;
         SET plan_cache_mode = {};",
        args.plan_cache_mode
    );
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(move |connection, _| {
            let session = session.clone();
            Box::pin(async move {
                connection.execute(AssertSqlSafe(session)).await?;
                Ok(())
            })
        })
        .connect(&url_of(&admin, DATABASE))
        .await
        .expect("connect");
    let log = Log::new(Store::new(pool.clone()));

    for run in 1..=args.runs {
        sqlx::raw_sql(AssertSqlSafe(format!(
            "DO $$ BEGIN RAISE LOG 'evan-plan run {run}'; END $$"
        )))
        .execute(&pool)
        .await
        .expect("mark");
        let tag = format!("delivery:new-{run}");
        let selection = log.select(&query(&tag)).await.expect("select");
        let outcome = selection.append(event(&tag)).await.expect("append");
        assert_eq!(outcome, AppendOutcome::Recorded);
    }

    let statements: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT left(regexp_replace(statement, '\\s+', ' ', 'g'), 90), generic_plans, custom_plans
         FROM pg_prepared_statements ORDER BY prepare_time",
    )
    .fetch_all(&pool)
    .await
    .expect("prepared");
    for (statement, generic, custom) in statements {
        println!("generic {generic:2}  custom {custom:2}  {statement}");
    }
    report_table(&setup, "after the runs").await;
}
