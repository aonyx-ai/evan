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
//! the selection, as a decision does. `--mode mixed` makes each append
//! conditional with the probability `--share`.
//!
//! Without `--rate`, each writer appends as fast as it can. With `--rate`,
//! one task creates appends at random times, with that mean rate in appends
//! per second, and the writers take them from one queue. The time of an
//! append then starts at its arrival, so it includes the wait for a writer.
//!
//! With `--reader proxy` or `--reader direct`, one subscription reads the log
//! from its end at the start of the run, and the test gives the time from the
//! return of each append to the return of its event from the subscription.
//! The reader `proxy` uses the pool of the writers, so each of its statements
//! has the delay. The reader `direct` has a pool without the delay, so its
//! time shows what the reader waits for in the database. Its time starts at
//! the return of the append less the delay, which is the commit on the
//! server.
//!
//! With `--delay-ms`, the pool connects through a proxy in this process. The
//! proxy holds each reply of the server for that time, so that each statement
//! costs one round trip of that length. A thread that spins on the clock
//! sends the replies, because the timers of the kernel in a container are
//! too coarse for a delay of a few milliseconds.
#![allow(clippy::print_stdout, clippy::expect_used, clippy::unwrap_used, missing_docs)]
#![allow(clippy::missing_docs_in_private_items, clippy::missing_panics_doc)]

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, mpsc};

use evan::{AppendOutcome, Event, Kind, Log, Query, QueryItem, Tag};
use evan_postgres::Store;
use evan_postgres::timings::{self, AppendTimings};
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, Connection, PgConnection, PgPool};

const TEMPLATE: &str = "evan_load_template";
const DATABASE: &str = "evan_load";
const ACCOUNTS: u64 = 10_000;
const REGIONS: u64 = 20;
const KINDS: u64 = 8;
const PAYLOAD_BYTES: usize = 256;

/// The number of accounts that the appends of the run use, from
/// `EVAN_LOAD_ACCOUNTS`. With fewer accounts, more appends share a tag with
/// the query of a conditional append.
fn accounts() -> u64 {
    static ACCOUNTS_OF_RUN: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *ACCOUNTS_OF_RUN.get_or_init(|| {
        std::env::var("EVAN_LOAD_ACCOUNTS")
            .map(|value| value.parse().expect("EVAN_LOAD_ACCOUNTS"))
            .unwrap_or(ACCOUNTS)
    })
}

/// Whether the query of a conditional append selects a kind that no event
/// has, from `EVAN_LOAD_CONDITION=closed`. The selection is then always
/// empty, so its read costs the same for each number of accounts, and only
/// the waits for locks change.
fn condition_is_closed() -> bool {
    std::env::var("EVAN_LOAD_CONDITION").as_deref() == Ok("closed")
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Plain,
    Conditional,
    Mixed,
}

#[derive(Debug)]
struct Args {
    writers: usize,
    mode: Mode,
    seconds: u64,
    warmup: u64,
    events: u64,
    rate: Option<f64>,
    share: f64,
    delay: Option<Duration>,
    reader: Option<String>,
}

impl Args {
    fn share(&self) -> f64 {
        match self.mode {
            Mode::Plain => 0.0,
            Mode::Conditional => 1.0,
            Mode::Mixed => self.share,
        }
    }
}

fn args() -> Args {
    let mut args = Args {
        writers: 1,
        mode: Mode::Plain,
        seconds: 30,
        warmup: 5,
        events: 500_000,
        rate: None,
        share: 25.0 / 85.0,
        delay: None,
        reader: None,
    };
    let mut iter = std::env::args().skip(1);
    while let Some(flag) = iter.next() {
        let value = iter.next().expect("each flag needs a value");
        match flag.as_str() {
            "--writers" => args.writers = value.parse().expect("--writers"),
            "--seconds" => args.seconds = value.parse().expect("--seconds"),
            "--warmup" => args.warmup = value.parse().expect("--warmup"),
            "--events" => args.events = value.parse().expect("--events"),
            "--rate" => args.rate = Some(value.parse().expect("--rate")),
            "--share" => args.share = value.parse().expect("--share"),
            "--reader" => args.reader = Some(value),
            "--delay-ms" => {
                args.delay = Some(Duration::from_secs_f64(
                    value.parse::<f64>().expect("--delay-ms") / 1000.0,
                ));
            }
            "--mode" => {
                args.mode = match value.as_str() {
                    "plain" => Mode::Plain,
                    "conditional" => Mode::Conditional,
                    "mixed" => Mode::Mixed,
                    other => panic!("unknown mode {other}"),
                }
            }
            other => panic!("unknown flag {other}"),
        }
    }
    args
}

/// A reply of the server that the proxy sends at `due`
struct Reply {
    due: Instant,
    client: Arc<TcpStream>,
    bytes: Vec<u8>,
}

/// Starts a proxy to `upstream` that delays each reply, and returns its port
fn start_proxy(upstream: String, delay: Duration) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind proxy");
    let port = listener.local_addr().expect("proxy address").port();
    let (sender, receiver) = std::sync::mpsc::channel::<Reply>();

    std::thread::spawn(move || {
        let mut queue = VecDeque::new();
        loop {
            if queue.is_empty() {
                let Ok(reply) = receiver.recv() else {
                    return;
                };
                queue.push_back(reply);
            }
            while let Ok(reply) = receiver.try_recv() {
                queue.push_back(reply);
            }
            let Some(front) = queue.front() else {
                continue;
            };
            if Instant::now() < front.due {
                std::hint::spin_loop();
                continue;
            }
            let reply = queue.pop_front().expect("front");
            if reply.bytes.is_empty() {
                let _ = reply.client.shutdown(Shutdown::Write);
            } else {
                let _ = (&*reply.client).write_all(&reply.bytes);
            }
        }
    });

    std::thread::spawn(move || {
        for client in listener.incoming() {
            let client = client.expect("accept");
            let server = TcpStream::connect(&upstream).expect("connect upstream");
            client.set_nodelay(true).expect("nodelay");
            server.set_nodelay(true).expect("nodelay");
            let client = Arc::new(client);
            let server = Arc::new(server);

            let (from, to) = (Arc::clone(&client), Arc::clone(&server));
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut &*from, &mut &*to);
                let _ = to.shutdown(Shutdown::Write);
            });

            let sender = sender.clone();
            std::thread::spawn(move || {
                let mut buffer = vec![0_u8; 64 * 1024];
                loop {
                    let read = (&*server).read(&mut buffer).unwrap_or(0);
                    let reply = Reply {
                        due: Instant::now() + delay,
                        client: Arc::clone(&client),
                        bytes: buffer[..read].to_vec(),
                    };
                    if sender.send(reply).is_err() || read == 0 {
                        return;
                    }
                }
            });
        }
    });

    port
}

/// Returns the URL of `url` with the host and port of the proxy
fn through_proxy(url: &str, port: u16) -> String {
    let (credentials, rest) = url.rsplit_once('@').expect("the URL needs a host");
    let (_, path) = rest.split_once('/').expect("the URL needs a database");
    format!("{credentials}@127.0.0.1:{port}/{path}")
}

/// Returns the host and port of `url`
fn host_of(url: &str) -> String {
    let (_, rest) = url.rsplit_once('@').expect("the URL needs a host");
    let (host, _) = rest.split_once('/').expect("the URL needs a database");
    host.to_owned()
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
        // The guard `tags` takes a lock for each tag of each row, and one
        // statement that seeds the log would hold all of them.
        sqlx::query("UPDATE evan_guard SET mode = 'log'")
            .execute(&pool)
            .await
            .ok();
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
    let kinds = if condition_is_closed() {
        vec![Kind::new("account.closed")]
    } else {
        vec![Kind::new("kind.0"), Kind::new("kind.1")]
    };
    Query::any_of([QueryItem::builder()
        .kinds(kinds)
        .tags([Tag::new(format!("account:{account}"))])
        .build()])
}

#[derive(Debug, Default)]
struct WriterResult {
    plain: Vec<Duration>,
    conditional: Vec<Duration>,
    appends: Vec<Duration>,
    selects: Vec<Duration>,
    outdated: u64,
}

impl WriterResult {
    fn extend(&mut self, other: Self) {
        self.plain.extend(other.plain);
        self.conditional.extend(other.conditional);
        self.appends.extend(other.appends);
        self.selects.extend(other.selects);
        self.outdated += other.outdated;
    }

    fn count(&self) -> usize {
        self.plain.len() + self.conditional.len()
    }
}

/// One append that a writer performs
#[derive(Clone, Copy, Debug)]
struct Job {
    arrival: Instant,
    conditional: bool,
    account: u64,
    region: u64,
    n: u64,
}

/// A generator of random numbers that needs no dependency
struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn job(&mut self, arrival: Instant, share: f64, seq: &AtomicU64) -> Job {
        let state = self.next();
        Job {
            arrival,
            conditional: self.unit() < share,
            account: state % accounts(),
            region: (state >> 20) % REGIONS,
            n: seq.fetch_add(1, Ordering::Relaxed),
        }
    }
}

/// The time at which the append of each event returned
type Returns = Arc<std::sync::Mutex<HashMap<[u8; 16], Instant>>>;

async fn perform(
    log: &Log,
    job: Job,
    measure_from: Instant,
    result: &mut WriterResult,
    returns: &Returns,
) {
    if job.conditional {
        let selection = log.select(&query(job.account)).await.expect("select");
        let selected = Instant::now();
        let event = event(0, job.account, job.region);
        let id = event.id().to_bytes();
        let outcome = selection.append(event).await.expect("append");
        returns.lock().unwrap().insert(id, Instant::now());
        if job.arrival >= measure_from {
            result.selects.push(selected - job.arrival);
            result.appends.push(selected.elapsed());
            result.conditional.push(job.arrival.elapsed());
            if outcome == AppendOutcome::SelectionOutdated {
                result.outdated += 1;
            }
        }
    } else {
        let event = event(job.n % KINDS, job.account, job.region);
        let id = event.id().to_bytes();
        log.append(event).await.expect("append");
        returns.lock().unwrap().insert(id, Instant::now());
        if job.arrival >= measure_from {
            result.plain.push(job.arrival.elapsed());
        }
    }
}

/// Appends as fast as it can until `until`
async fn closed_writer(
    log: Log,
    share: f64,
    index: u64,
    measure_from: Instant,
    until: Instant,
    seq: Arc<AtomicU64>,
    returns: Returns,
) -> WriterResult {
    let mut result = WriterResult::default();
    let mut random = XorShift(index.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    while Instant::now() < until {
        let job = random.job(Instant::now(), share, &seq);
        perform(&log, job, measure_from, &mut result, &returns).await;
    }
    result
}

/// Takes appends from the queue until the queue closes
async fn queue_writer(
    log: Log,
    queue: Arc<Mutex<mpsc::UnboundedReceiver<Job>>>,
    measure_from: Instant,
    returns: Returns,
) -> WriterResult {
    let mut result = WriterResult::default();
    loop {
        let Some(job) = queue.lock().await.recv().await else {
            break;
        };
        perform(&log, job, measure_from, &mut result, &returns).await;
    }
    result
}

/// Reads the log from its end at the start of the run, and returns the time
/// at which the subscription returned each event
///
/// The reader asks again 1 ms after the log returned no event.
async fn reader(log: Log, done: Arc<AtomicBool>) -> Vec<([u8; 16], Instant)> {
    let mut subscription = log.subscribe("load-reader");
    let mut read = Vec::new();
    loop {
        let finished = done.load(Ordering::Relaxed);
        match subscription.next().await.expect("next") {
            Some(event) => read.push((event.id().to_bytes(), Instant::now())),
            None if finished => return read,
            None => tokio::time::sleep(Duration::from_millis(1)).await,
        }
    }
}

/// Creates appends at random times with a mean of `rate` per second
async fn arrivals(
    rate: f64,
    share: f64,
    until: Instant,
    seq: Arc<AtomicU64>,
    sender: mpsc::UnboundedSender<Job>,
) {
    let mut random = XorShift(0x2545_F491_4F6C_DD1D);
    let mut next = Instant::now();
    while next < until {
        tokio::time::sleep_until(next.into()).await;
        sender
            .send(random.job(next, share, &seq))
            .expect("queue");
        let gap = -(1.0 - random.unit()).ln() / rate;
        next += Duration::from_secs_f64(gap);
    }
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
        "mean {:7.3}  p50 {:7.3}  p95 {:7.3}  p99 {:7.3}  max {:8.3}",
        ms(mean),
        at(0.5),
        at(0.95),
        at(0.99),
        ms(values[values.len() - 1])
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
    let direct = url.clone();
    let url = match args.delay {
        None => url,
        Some(delay) => through_proxy(&url, start_proxy(host_of(&url), delay)),
    };
    let pool = PgPoolOptions::new()
        .max_connections(u32::try_from(args.writers).unwrap() + 4)
        .min_connections(u32::try_from(args.writers).unwrap())
        .connect(&url)
        .await
        .expect("connect");
    evan_postgres::migrate(&pool).await.expect("migrate the copy");
    let log = Log::new(Store::new(pool.clone()));
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM evan_events")
        .fetch_one(&pool)
        .await
        .expect("count");
    sqlx::raw_sql("CREATE EXTENSION IF NOT EXISTS pg_stat_statements")
        .execute(&pool)
        .await
        .expect("extension");

    sqlx::query(
        "INSERT INTO evan_subscriptions (name, position)
         SELECT 'load-reader', COALESCE(MAX(position), 0) FROM evan_events",
    )
    .execute(&pool)
    .await
    .expect("place of the reader");
    let returns: Returns = Arc::default();
    let done = Arc::new(AtomicBool::new(false));
    let reading = match args.reader.as_deref() {
        None => None,
        Some("proxy") => Some(tokio::spawn(reader(log.clone(), Arc::clone(&done)))),
        Some("direct") => {
            let pool = PgPool::connect(&direct).await.expect("connect the reader");
            let log = Log::new(Store::new(pool));
            Some(tokio::spawn(reader(log, Arc::clone(&done))))
        }
        Some(other) => panic!("unknown reader {other}"),
    };

    let start = Instant::now();
    let measure_from = start + Duration::from_secs(args.warmup);
    let until = measure_from + Duration::from_secs(args.seconds);
    let seq = Arc::new(AtomicU64::new(0));
    let share = args.share();
    let handles: Vec<_> = match args.rate {
        None => (0..args.writers)
            .map(|index| {
                tokio::spawn(closed_writer(
                    log.clone(),
                    share,
                    index as u64 + 1,
                    measure_from,
                    until,
                    Arc::clone(&seq),
                    Arc::clone(&returns),
                ))
            })
            .collect(),
        Some(rate) => {
            let (sender, receiver) = mpsc::unbounded_channel();
            let queue = Arc::new(Mutex::new(receiver));
            tokio::spawn(arrivals(rate, share, until, Arc::clone(&seq), sender));
            (0..args.writers)
                .map(|_| {
                    tokio::spawn(queue_writer(
                        log.clone(),
                        Arc::clone(&queue),
                        measure_from,
                        Arc::clone(&returns),
                    ))
                })
                .collect()
        }
    };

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

    let mut result = WriterResult::default();
    for handle in handles {
        result.extend(handle.await.expect("writer"));
    }
    let samples = timings::take();
    let elapsed = Duration::from_secs(args.seconds);
    done.store(true, Ordering::Relaxed);
    let read = match reading {
        Some(reading) => reading.await.expect("reader"),
        None => Vec::new(),
    };

    let held: Duration = samples.iter().map(|sample| sample.held).sum();
    println!();
    println!(
        "guard {}  writers {}  mode {:?}  share {:.3}  rate {:?}  delay {:?}  log {} events  window {} s",
        std::env::var("EVAN_GUARD").unwrap_or_else(|_| "log".into()),
        args.writers, args.mode, share, args.rate, args.delay, before, args.seconds
    );
    println!(
        "accounts {}  condition {}",
        accounts(),
        if condition_is_closed() { "closed (a kind that no event has)" } else { "kind.0 or kind.1" }
    );
    println!(
        "appends/s {:9.1}  plain {}  conditional {}  outdated {}  lock busy {:5.1} %",
        result.count() as f64 / args.seconds as f64,
        result.plain.len(),
        result.conditional.len(),
        result.outdated,
        100.0 * held.as_secs_f64() / elapsed.as_secs_f64()
    );
    let mut all = result.plain.clone();
    all.extend(result.conditional.iter().copied());
    println!("client, ms, from the arrival");
    println!("  all     {}", percentiles(all));
    println!("  plain   {}", percentiles(result.plain));
    println!("  cond    {}", percentiles(result.conditional));
    println!("client, ms, of the conditional appends");
    println!("  select  {}", percentiles(result.selects));
    println!("  append  {}", percentiles(result.appends));
    for (name, conditional) in [("without a condition", false), ("with a condition", true)] {
        let samples: Vec<AppendTimings> = samples
            .iter()
            .copied()
            .filter(|sample| sample.conditional == conditional)
            .collect();
        println!("client, ms, of each append {name} that owns its transaction");
        println!("  begin   {}", percentiles(column(&samples, |s| s.begin)));
        println!("  lock    {}", percentiles(column(&samples, |s| s.lock)));
        println!("  insert  {}", percentiles(column(&samples, |s| s.insert)));
        if samples.iter().any(|s| !s.exists.is_zero()) {
            println!("  exists  {}", percentiles(column(&samples, |s| s.exists)));
        }
        println!("  commit  {}", percentiles(column(&samples, |s| s.commit)));
        println!("  held    {}", percentiles(column(&samples, |s| s.held)));
    }
    if let Some(reader) = &args.reader {
        let returns = returns.lock().unwrap();
        // The proxy holds the reply of `COMMIT` for the delay. A reader
        // without the delay can thus return an event before its append
        // returns, so its time starts at the commit on the server.
        let head_start = match reader.as_str() {
            "direct" => args.delay.unwrap_or_default(),
            _ => Duration::ZERO,
        };
        let lags: Vec<Duration> = read
            .iter()
            .filter_map(|(id, at)| {
                let returned = returns.get(id)?;
                (*returned >= measure_from)
                    .then(|| at.saturating_duration_since(*returned - head_start))
            })
            .collect();
        println!(
            "reader ({reader}): returned {} of {} events; ms, from the return of the append, less {:?}, to the return of the event",
            read.len(),
            returns.len(),
            head_start
        );
        println!("  lag     {}", percentiles(lags));
        let watermark: Option<(i64, f64, f64)> = sqlx::query_as(
            "SELECT calls, mean_exec_time, max_exec_time FROM pg_stat_statements
             WHERE query = 'SELECT evan_watermark()'
               AND dbid = (SELECT oid FROM pg_database WHERE datname = current_database())",
        )
        .fetch_optional(&pool)
        .await
        .expect("watermark");
        if let Some((calls, mean, max)) = watermark {
            println!("  watermark on the server: calls {calls}  mean {mean:.3} ms  max {max:.3} ms");
        }
    }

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
