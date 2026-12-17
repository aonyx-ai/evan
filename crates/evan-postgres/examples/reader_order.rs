//! A stress test of the order that a reader sees, for the prototype of the
//! watermark
//!
//! Run it with:
//!
//! ```text
//! DATABASE_URL=postgres://postgres:postgres@localhost:54382/postgres \
//!   cargo run --release -p evan-postgres --example reader_order -- \
//!   --writers 40 --seconds 30 --hold-ms 20 --pause-ms 200
//! ```
//!
//! Each writer appends in a transaction of its own. It waits for a random
//! time of up to `--hold-ms` before it ends the transaction, and it rolls
//! back one transaction of ten. Thus the appends commit out of the order of
//! their positions. Each writer also waits for a random time of up to
//! `--pause-ms` before each append, so that the readers stay at the end of
//! the log. Four readers read the log at the same time:
//!
//! - `subscription` is a subscription of the log, as the prototype reads.
//! - `advance` is a transactional subscription, as the prototype reads.
//! - `one statement` reads the watermark inside the statement that reads
//!   the event.
//! - `no watermark` reads the next position, as the crate reads today.
//!
//! At the end, the test compares what each reader returned with the table.
//!
//! `--mode watermark` measures the statement that reads the watermark while
//! `--writers` transactions are open.
#![allow(clippy::print_stdout, clippy::expect_used, clippy::unwrap_used, missing_docs)]
#![allow(clippy::missing_docs_in_private_items, clippy::missing_panics_doc)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use evan::{Event, Kind, Log, Query, QueryItem};
use evan_postgres::{Store, TransactionalSubscription, append_in_transaction};
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool};

const DATABASE: &str = "evan_order";

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn url_of(admin: &str, database: &str) -> String {
    let (base, _) = admin.rsplit_once('/').expect("the URL needs a database");
    format!("{base}/{database}")
}

async fn prepare(admin: &str) -> PgPool {
    let mut connection = PgConnection::connect(admin).await.expect("connect");
    sqlx::raw_sql(AssertSqlSafe(format!("DROP DATABASE IF EXISTS {DATABASE} WITH (FORCE)")))
        .execute(&mut connection)
        .await
        .expect("drop");
    sqlx::raw_sql(AssertSqlSafe(format!("CREATE DATABASE {DATABASE}")))
        .execute(&mut connection)
        .await
        .expect("create");
    connection.close().await.expect("close");

    let pool = PgPoolOptions::new()
        .max_connections(190)
        .connect(&url_of(admin, DATABASE))
        .await
        .expect("connect");
    evan_postgres::migrate(&pool).await.expect("migrate");

    pool
}

fn event() -> Event {
    Event::builder().kind("kind").payload(b"{}").build()
}

async fn writer(pool: PgPool, index: u64, hold: u64, pause: u64, until: Instant) -> (u64, u64) {
    let log = Log::new(Store::new(pool.clone()));
    let mut random = XorShift(index.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut committed, mut rolled_back) = (0, 0);
    while Instant::now() < until {
        if pause > 0 {
            let wait = random.next() % (pause * 1000);
            tokio::time::sleep(Duration::from_micros(wait)).await;
        }
        let choice = random.next();
        if choice % 4 == 0 {
            log.append(event()).await.expect("append");
            committed += 1;
            continue;
        }
        let mut transaction = pool.begin().await.expect("begin");
        append_in_transaction(&mut transaction, event())
            .await
            .expect("append");
        if hold > 0 && (choice >> 8) % 2 == 0 {
            let wait = (choice >> 16) % (hold * 1000);
            tokio::time::sleep(Duration::from_micros(wait)).await;
        }
        if (choice >> 40) % 10 == 0 {
            transaction.rollback().await.expect("rollback");
            rolled_back += 1;
        } else {
            transaction.commit().await.expect("commit");
            committed += 1;
        }
    }

    (committed, rolled_back)
}

async fn read_subscription(pool: PgPool, done: Arc<AtomicBool>) -> Vec<Uuid> {
    let log = Log::new(Store::new(pool));
    let mut subscription = log.subscribe("subscription");
    let mut ids = Vec::new();
    loop {
        let finished = done.load(Ordering::Relaxed);
        match subscription.next().await.expect("next") {
            Some(event) => ids.push(Uuid::from_bytes(event.id().to_bytes())),
            None if finished => return ids,
            None => tokio::task::yield_now().await,
        }
    }
}

async fn read_advance(pool: PgPool, done: Arc<AtomicBool>) -> Vec<Uuid> {
    let subscription = TransactionalSubscription::builder()
        .name("advance")
        .query(Query::any_of([QueryItem::builder()
            .kinds([Kind::new("kind")])
            .build()]))
        .build();
    let mut ids = Vec::new();
    loop {
        let finished = done.load(Ordering::Relaxed);
        let mut transaction = pool.begin().await.expect("begin");
        let next = subscription.advance(&mut transaction).await.expect("advance");
        transaction.commit().await.expect("commit");
        match next {
            Some(event) => ids.push(Uuid::from_bytes(event.id().to_bytes())),
            None if finished => return ids,
            None => tokio::task::yield_now().await,
        }
    }
}

async fn read_statement(pool: PgPool, done: Arc<AtomicBool>, statement: &'static str) -> Vec<Uuid> {
    let mut position = 0_i64;
    let mut ids = Vec::new();
    loop {
        let finished = done.load(Ordering::Relaxed);
        let next: Option<(i64, Uuid)> = sqlx::query_as(statement)
            .bind(position)
            .fetch_optional(&pool)
            .await
            .expect("read");
        match next {
            Some((next, id)) => {
                position = next;
                ids.push(id);
            }
            None if finished => return ids,
            None => tokio::task::yield_now().await,
        }
    }
}

fn report(name: &str, read: &[Uuid], table: &[Uuid]) {
    let place: std::collections::HashMap<&Uuid, usize> =
        table.iter().enumerate().map(|(index, id)| (id, index)).collect();
    let seen: std::collections::HashSet<&Uuid> = read.iter().collect();
    let missing = table.iter().filter(|id| !seen.contains(id)).count();
    let unknown = read.iter().filter(|id| !place.contains_key(id)).count();
    let out_of_order = read
        .windows(2)
        .filter(|pair| place.get(&pair[0]) >= place.get(&pair[1]))
        .count();
    println!(
        "  {name:14} returned {:7}  skipped {missing:6}  not in the table {unknown}  out of order {out_of_order}  duplicates {}",
        read.len(),
        read.len() - seen.len(),
    );
}

async fn order(pool: PgPool, writers: u64, seconds: u64, hold: u64, pause: u64) {
    let until = Instant::now() + Duration::from_secs(seconds);
    let done = Arc::new(AtomicBool::new(false));
    let readers = [
        tokio::spawn(read_subscription(pool.clone(), Arc::clone(&done))),
        tokio::spawn(read_advance(pool.clone(), Arc::clone(&done))),
        tokio::spawn(read_statement(
            pool.clone(),
            Arc::clone(&done),
            "SELECT position, id FROM evan_events
             WHERE position > $1 AND position <= (SELECT evan_watermark())
             ORDER BY position LIMIT 1",
        )),
        tokio::spawn(read_statement(
            pool.clone(),
            Arc::clone(&done),
            "SELECT position, id FROM evan_events WHERE position > $1 ORDER BY position LIMIT 1",
        )),
    ];
    let handles: Vec<_> = (0..writers)
        .map(|index| tokio::spawn(writer(pool.clone(), index + 1, hold, pause, until)))
        .collect();
    let (mut committed, mut rolled_back) = (0, 0);
    for handle in handles {
        let (commits, rollbacks) = handle.await.expect("writer");
        committed += commits;
        rolled_back += rollbacks;
    }
    done.store(true, Ordering::Relaxed);

    let table: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM evan_events ORDER BY position")
        .fetch_all(&pool)
        .await
        .expect("table");
    println!(
        "writers {writers}  seconds {seconds}  hold up to {hold} ms  pause up to {pause} ms  committed {committed}  rolled back {rolled_back}  in the table {}",
        table.len()
    );
    for (name, reader) in ["subscription", "advance", "one statement", "no watermark"]
        .into_iter()
        .zip(readers)
    {
        report(name, &reader.await.expect("reader"), &table);
    }
}

async fn watermark(pool: PgPool, open: u64) {
    let mut transactions = Vec::new();
    for _ in 0..open {
        let mut transaction = pool.begin().await.expect("begin");
        append_in_transaction(&mut transaction, event())
            .await
            .expect("append");
        transactions.push(transaction);
    }
    let locks: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_locks")
        .fetch_one(&pool)
        .await
        .expect("locks");
    let mut connection = pool.acquire().await.expect("acquire");
    for _ in 0..200 {
        sqlx::query("SELECT evan_watermark()")
            .execute(&mut *connection)
            .await
            .expect("warm up");
    }
    let started = Instant::now();
    for _ in 0..2000 {
        sqlx::query("SELECT evan_watermark()")
            .execute(&mut *connection)
            .await
            .expect("watermark");
    }
    let client = started.elapsed().as_secs_f64() * 1000.0 / 2000.0;
    let server: f64 = sqlx::query_scalar(
        "SELECT (extract(epoch FROM clock_timestamp() - started) * 1000 / 2000)::float8
         FROM (SELECT clock_timestamp() AS started,
                      (SELECT count(evan_watermark()) FROM generate_series(1, 2000))) AS run",
    )
    .fetch_one(&mut *connection)
    .await
    .expect("server");
    println!(
        "open transactions {open:4}  rows in pg_locks {locks:5}  watermark: client {client:.3} ms  server {server:.3} ms"
    );
}

#[tokio::main]
async fn main() {
    let (mut writers, mut seconds, mut hold, mut pause, mut mode) = (40, 20, 20, 200, "order".to_owned());
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let value = iter.next().expect("each flag needs a value");
        match flag.as_str() {
            "--writers" => writers = value.parse().expect("--writers"),
            "--seconds" => seconds = value.parse().expect("--seconds"),
            "--hold-ms" => hold = value.parse().expect("--hold-ms"),
            "--pause-ms" => pause = value.parse().expect("--pause-ms"),
            "--mode" => mode = value,
            other => panic!("unknown flag {other}"),
        }
    }
    let admin = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let pool = prepare(&admin).await;
    match mode.as_str() {
        "order" => order(pool, writers, seconds, hold, pause).await,
        "watermark" => watermark(pool, writers).await,
        other => panic!("unknown mode {other}"),
    }
}
