//! PROTOTYPE, never merged. The scenarios of the ticket aonyx-ai/evan#91
//!
//! Run the file one time for each guard:
//!
//! ```text
//! EVAN_GUARD=shared cargo test -p evan-postgres --test guards -- --nocapture
//! EVAN_GUARD=tags   cargo test -p evan-postgres --test guards -- --nocapture
//! EVAN_GUARD=log    cargo test -p evan-postgres --test guards -- --nocapture
//! ```
//!
//! The guard `log` is the reader prototype. It fails the tests that show
//! its two faults. The tests `waits_*` and `deadlock_*` assert nothing. They
//! print which appends wait for which, and what PostgreSQL does when two
//! transactions wait for each other.
#![allow(
    clippy::expect_used,
    clippy::missing_panics_doc,
    clippy::print_stdout,
    clippy::unwrap_used,
    missing_docs,
    reason = "The prototype is a throwaway."
)]

use std::time::{Duration, Instant};

use evan::{AppendOutcome, Event, Kind, Log, Query, QueryItem, Tag};
use evan_postgres::{
    ConditionalAppendOutcome, Store, append_in_transaction, append_in_transaction_unless_selected,
    migrate, select_in_transaction,
};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::types::Uuid;
use sqlx::{PgPool, Postgres, Transaction};

/// The time after which a test says that an append waits
const WAIT: Duration = Duration::from_millis(300);

fn event(kind: &str, tags: &[&str]) -> Event {
    Event::builder()
        .kind(kind)
        .tags(tags.iter().copied().map(Tag::new))
        .payload(b"{}")
        .build()
}

fn query(kinds: &[&str], tags: &[&str]) -> Query {
    Query::any_of([QueryItem::builder()
        .kinds(kinds.iter().copied().map(Kind::new))
        .tags(tags.iter().copied().map(Tag::new))
        .build()])
}

async fn pool(options: PgPoolOptions, connect: PgConnectOptions) -> PgPool {
    let pool = options
        .max_connections(20)
        .connect_with(connect)
        .await
        .expect("the pool should connect");
    migrate(&pool).await.expect("the migrations should succeed");

    pool
}

fn log(pool: &PgPool) -> Log {
    Log::new(Store::new(pool.clone()))
}

async fn begin(pool: &PgPool) -> Transaction<'static, Postgres> {
    pool.begin().await.expect("the transaction should begin")
}

async fn open_append(pool: &PgPool, event: Event) -> Transaction<'static, Postgres> {
    let mut transaction = begin(pool).await;
    append_in_transaction(&mut transaction, event)
        .await
        .expect("the append should succeed");

    transaction
}

async fn open_conditional(
    pool: &PgPool,
    event: Event,
    query: &Query,
) -> (Transaction<'static, Postgres>, ConditionalAppendOutcome) {
    let mut transaction = begin(pool).await;
    let outcome = append_in_transaction_unless_selected(&mut transaction, event, query)
        .await
        .expect("the conditional append should succeed");

    (transaction, outcome)
}

async fn commit(transaction: Transaction<'static, Postgres>) {
    transaction.commit().await.expect("the commit should succeed");
}

async fn commit_after(transaction: Transaction<'static, Postgres>, pause: Duration) {
    tokio::time::sleep(pause).await;
    commit(transaction).await;
}

async fn position(pool: &PgPool, event: &Event) -> i64 {
    sqlx::query_scalar("SELECT position FROM evan_events WHERE id = $1")
        .bind(Uuid::from_bytes(event.id().to_bytes()))
        .fetch_one(pool)
        .await
        .expect("the event should be recorded")
}

/// Draws three positions, as appends of other transactions do while a test
/// holds an append open
async fn draw_positions(pool: &PgPool) {
    for _ in 0..3 {
        sqlx::query("SELECT nextval('evan_events_position_seq')")
            .execute(pool)
            .await
            .expect("the sequence should give a position");
    }
}

// --- Scenario: two conditional appends select the same events ---

#[sqlx::test(migrations = false)]
async fn conditional_appends_of_one_selection_at_the_same_time_record_one_event(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["seat.booked"], &["seat:12A"]);
    let mut selections = Vec::new();
    for _ in 0..10 {
        selections.push(log(&pool).select(&query).await.expect("select should succeed"));
    }
    let mut handles = Vec::new();
    for selection in selections {
        handles.push(tokio::spawn(async move {
            selection
                .append(event("seat.booked", &["seat:12A", "flight:1"]))
                .await
                .expect("append should succeed")
        }));
    }

    let mut recorded = 0;
    for handle in handles {
        if handle.await.expect("the task should finish") == AppendOutcome::Recorded {
            recorded += 1;
        }
    }

    assert_eq!(recorded, 1);
}

#[sqlx::test(migrations = false)]
async fn conditional_appends_in_transactions_at_the_same_time_record_one_event(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["seat.booked"], &["seat:12A"]);
    let mut handles = Vec::new();
    for _ in 0..10 {
        let (pool, query) = (pool.clone(), query.clone());
        handles.push(tokio::spawn(async move {
            let (transaction, outcome) =
                open_conditional(&pool, event("seat.booked", &["seat:12A", "flight:1"]), &query)
                    .await;
            commit_after(transaction, Duration::from_millis(20)).await;
            outcome
        }));
    }

    let mut recorded = 0;
    for handle in handles {
        if handle.await.expect("the task should finish") == ConditionalAppendOutcome::Recorded {
            recorded += 1;
        }
    }

    assert_eq!(recorded, 1);
}

// --- Scenario: an append without a condition records a selected event while
// --- a conditional append is open ---

#[sqlx::test(migrations = false)]
async fn conditional_append_while_an_append_of_a_selected_event_is_open_returns_refused(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["seat.booked"], &["seat:12A"]);
    let earlier = open_append(&pool, event("seat.booked", &["seat:12A", "flight:1"])).await;

    let conditional = tokio::spawn({
        let (pool, query) = (pool.clone(), query.clone());
        async move {
            let (transaction, outcome) =
                open_conditional(&pool, event("seat.booked", &["seat:12A"]), &query).await;
            commit(transaction).await;
            outcome
        }
    });
    commit_after(earlier, WAIT).await;
    let outcome = conditional.await.expect("the task should finish");

    assert_eq!(outcome, ConditionalAppendOutcome::Refused);
}

#[sqlx::test(migrations = false)]
async fn append_of_a_selected_event_while_a_conditional_append_is_open_gets_a_higher_position(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["seat.booked"], &["seat:12A"]);
    let conditional = event("seat.booked", &["seat:12A"]);
    let (open, _) = open_conditional(&pool, conditional.clone(), &query).await;
    draw_positions(&pool).await;

    let plain = event("seat.booked", &["seat:12A", "flight:1"]);
    let appending = tokio::spawn({
        let (pool, plain) = (pool.clone(), plain.clone());
        async move { commit(open_append(&pool, plain).await).await }
    });
    commit_after(open, WAIT).await;
    appending.await.expect("the task should finish");

    assert!(position(&pool, &plain).await > position(&pool, &conditional).await);
}

// --- Scenario: a selection reads while an append with a lower position is
// --- open ---

#[sqlx::test(migrations = false)]
async fn append_through_a_selection_that_read_before_a_lower_position_committed_returns_outdated(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["seat.booked"], &["seat:12A"]);
    let lower = open_append(&pool, event("seat.booked", &["seat:12A", "flight:1"])).await;
    commit(open_append(&pool, event("other", &["other:1"])).await).await;
    let selection = log(&pool).select(&query).await.expect("select should succeed");
    commit(lower).await;

    let outcome = selection
        .append(event("seat.booked", &["seat:12A"]))
        .await
        .expect("append should succeed");

    assert_eq!(outcome, AppendOutcome::SelectionOutdated);
}

#[sqlx::test(migrations = false)]
async fn append_in_transaction_through_a_selection_that_read_before_a_lower_position_committed_returns_outdated(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["seat.booked"], &["seat:12A"]);
    let lower = open_append(&pool, event("seat.booked", &["seat:12A", "flight:1"])).await;
    commit(open_append(&pool, event("other", &["other:1"])).await).await;
    let mut transaction = begin(&pool).await;
    let selection = select_in_transaction(&mut transaction, &query)
        .await
        .expect("select should succeed");
    commit(lower).await;

    let outcome = selection
        .append(&mut transaction, event("seat.booked", &["seat:12A"]))
        .await
        .expect("append should succeed");

    assert_eq!(outcome, AppendOutcome::SelectionOutdated);
}

#[sqlx::test(migrations = false)]
async fn append_through_a_selection_that_saw_an_event_after_an_open_position_returns_recorded(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["seat.booked", "seat.released"], &["seat:12A"]);
    let lower = open_append(&pool, event("other", &["other:1"])).await;
    commit(open_append(&pool, event("seat.booked", &["seat:12A"])).await).await;
    let selection = log(&pool).select(&query).await.expect("select should succeed");
    let seen = selection.events().len();
    commit(lower).await;

    let outcome = selection
        .append(event("seat.released", &["seat:12A"]))
        .await
        .expect("append should succeed");

    assert_eq!((seen, outcome), (1, AppendOutcome::Recorded));
}

// --- Scenario: a query has two tags, and a query has kinds and no tags ---

#[sqlx::test(migrations = false)]
async fn conditional_append_with_two_tags_while_an_append_with_both_tags_is_open_returns_refused(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["seat.booked"], &["seat:12A", "flight:1"]);
    let earlier = open_append(&pool, event("seat.booked", &["flight:1", "seat:12A", "x:1"])).await;

    let conditional = tokio::spawn({
        let (pool, query) = (pool.clone(), query.clone());
        async move {
            let (transaction, outcome) =
                open_conditional(&pool, event("seat.booked", &["seat:12A", "flight:1"]), &query)
                    .await;
            commit(transaction).await;
            outcome
        }
    });
    commit_after(earlier, WAIT).await;
    let outcome = conditional.await.expect("the task should finish");

    assert_eq!(outcome, ConditionalAppendOutcome::Refused);
}

#[sqlx::test(migrations = false)]
async fn conditional_append_with_two_tags_after_an_append_with_one_of_them_returns_recorded(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["seat.booked"], &["seat:12A", "flight:1"]);
    commit(open_append(&pool, event("seat.booked", &["seat:12A", "flight:2"])).await).await;

    let (transaction, outcome) =
        open_conditional(&pool, event("seat.booked", &["seat:12A", "flight:1"]), &query).await;
    commit(transaction).await;

    assert_eq!(outcome, ConditionalAppendOutcome::Recorded);
}

#[sqlx::test(migrations = false)]
async fn conditional_append_with_kinds_and_no_tags_while_an_append_of_the_kind_is_open_returns_refused(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["shop.closed"], &[]);
    let earlier = open_append(&pool, event("shop.closed", &["shop:1"])).await;

    let conditional = tokio::spawn({
        let (pool, query) = (pool.clone(), query.clone());
        async move {
            let (transaction, outcome) =
                open_conditional(&pool, event("shop.closed", &[]), &query).await;
            commit(transaction).await;
            outcome
        }
    });
    commit_after(earlier, WAIT).await;
    let outcome = conditional.await.expect("the task should finish");

    assert_eq!(outcome, ConditionalAppendOutcome::Refused);
}

#[sqlx::test(migrations = false)]
async fn append_of_a_kind_while_a_conditional_append_with_kinds_and_no_tags_is_open_gets_a_higher_position(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let query = query(&["shop.closed"], &[]);
    let conditional = event("shop.closed", &[]);
    let (open, _) = open_conditional(&pool, conditional.clone(), &query).await;
    draw_positions(&pool).await;

    let plain = event("shop.closed", &["shop:1"]);
    let appending = tokio::spawn({
        let (pool, plain) = (pool.clone(), plain.clone());
        async move { commit(open_append(&pool, plain).await).await }
    });
    commit_after(open, WAIT).await;
    appending.await.expect("the task should finish");

    assert!(position(&pool, &plain).await > position(&pool, &conditional).await);
}

// --- Which appends wait for which ---

#[derive(Clone, Copy)]
enum Append {
    Plain {
        kind: &'static str,
        tags: &'static [&'static str],
    },
    Conditional {
        kind: &'static str,
        tags: &'static [&'static str],
        query_kinds: &'static [&'static str],
        query_tags: &'static [&'static str],
    },
}

/// Puts the number of the cell into each tag, so that each cell has tags of
/// its own
fn scoped(tags: &[&str], cell: usize) -> Vec<String> {
    tags.iter().map(|tag| format!("{tag}/{cell}")).collect()
}

async fn open(pool: &PgPool, append: Append, cell: usize) -> Transaction<'static, Postgres> {
    match append {
        Append::Plain { kind, tags } => {
            let tags = scoped(tags, cell);
            let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
            open_append(pool, event(kind, &tags)).await
        }
        Append::Conditional {
            kind,
            tags,
            query_kinds,
            query_tags,
        } => {
            let (tags, query_tags) = (scoped(tags, cell), scoped(query_tags, cell));
            let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
            let query_tags: Vec<&str> = query_tags.iter().map(String::as_str).collect();
            open_conditional(pool, event(kind, &tags), &query(query_kinds, &query_tags))
                .await
                .0
        }
    }
}

#[sqlx::test(migrations = false)]
async fn waits_of_an_append_for_an_open_append(options: PgPoolOptions, connect: PgConnectOptions) {
    let pool = pool(options, connect).await;
    let holders: [(&str, Append); 4] = [
        (
            "plain a [t:1 r:1]",
            Append::Plain { kind: "a", tags: &["t:1", "r:1"] },
        ),
        (
            "cond  a [t:1 r:1] unless a [t:1]",
            Append::Conditional {
                kind: "a",
                tags: &["t:1", "r:1"],
                query_kinds: &["a"],
                query_tags: &["t:1"],
            },
        ),
        (
            "cond  a [t:1 r:1] unless a [t:1 r:1]",
            Append::Conditional {
                kind: "a",
                tags: &["t:1", "r:1"],
                query_kinds: &["a"],
                query_tags: &["t:1", "r:1"],
            },
        ),
        (
            "cond  a [t:1 r:1] unless a []",
            Append::Conditional {
                kind: "a",
                tags: &["t:1", "r:1"],
                query_kinds: &["a"],
                query_tags: &[],
            },
        ),
    ];
    let requesters: [(&str, Append); 9] = [
        ("plain a [t:1 r:1]", Append::Plain { kind: "a", tags: &["t:1", "r:1"] }),
        ("plain a [t:2 r:1]", Append::Plain { kind: "a", tags: &["t:2", "r:1"] }),
        ("plain a [t:2 r:2]", Append::Plain { kind: "a", tags: &["t:2", "r:2"] }),
        ("plain b [t:2 r:2]", Append::Plain { kind: "b", tags: &["t:2", "r:2"] }),
        (
            "cond  a [t:1 r:1] unless a [t:1]",
            Append::Conditional {
                kind: "a",
                tags: &["t:1", "r:1"],
                query_kinds: &["a"],
                query_tags: &["t:1"],
            },
        ),
        (
            "cond  a [t:2 r:1] unless a [t:2]",
            Append::Conditional {
                kind: "a",
                tags: &["t:2", "r:1"],
                query_kinds: &["a"],
                query_tags: &["t:2"],
            },
        ),
        (
            "cond  b [t:2 r:2] unless b [t:2]",
            Append::Conditional {
                kind: "b",
                tags: &["t:2", "r:2"],
                query_kinds: &["b"],
                query_tags: &["t:2"],
            },
        ),
        (
            "cond  a [t:2 r:2] unless a []",
            Append::Conditional {
                kind: "a",
                tags: &["t:2", "r:2"],
                query_kinds: &["a"],
                query_tags: &[],
            },
        ),
        (
            "cond  b [t:2 r:2] unless b []",
            Append::Conditional {
                kind: "b",
                tags: &["t:2", "r:2"],
                query_kinds: &["b"],
                query_tags: &[],
            },
        ),
    ];

    println!("guard {}", std::env::var("EVAN_GUARD").unwrap_or_else(|_| "log".into()));
    let mut cell = 0;
    for (holder_name, holder) in holders {
        println!("while open: {holder_name}");
        for (requester_name, requester) in requesters {
            cell += 1;
            let held = open(&pool, holder, cell).await;
            let mut requesting = tokio::spawn({
                let pool = pool.clone();
                async move { commit(open(&pool, requester, cell).await).await }
            });
            let waits = tokio::time::timeout(WAIT, &mut requesting).await.is_err();
            commit(held).await;
            if waits {
                requesting.await.expect("the task should finish");
            }
            println!("  {:<38} {}", requester_name, if waits { "WAITS" } else { "-" });
        }
    }
}

// --- Scenario: the conditional append runs inside a transaction of the
// --- application ---

/// Runs `first` and `second` at the same time and prints how each ends
async fn report(
    name: &str,
    first: tokio::task::JoinHandle<Result<(), String>>,
    second: tokio::task::JoinHandle<Result<(), String>>,
) {
    let started = Instant::now();
    let first = tokio::time::timeout(Duration::from_secs(5), first).await;
    let second = tokio::time::timeout(Duration::from_secs(5), second).await;
    println!(
        "guard {} {name}: after {:.1} s, first {:?}, second {:?}",
        std::env::var("EVAN_GUARD").unwrap_or_else(|_| "log".into()),
        started.elapsed().as_secs_f64(),
        first.map(|joined| joined.expect("the task should finish")),
        second.map(|joined| joined.expect("the task should finish")),
    );
}

fn sqlstate(error: &evan::AppendEventError) -> String {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = source {
        if let Some(sqlx::Error::Database(database)) = current.downcast_ref::<sqlx::Error>() {
            return format!("SQLSTATE {}", database.code().unwrap_or_default());
        }
        source = current.source();
    }

    format!("{error:?}")
}

/// Two transactions append without a condition, and then each appends with
/// a condition
#[sqlx::test(migrations = false)]
async fn deadlock_of_two_transactions_that_append_and_then_append_with_a_condition(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let task = |tag: &'static str| {
        let pool = pool.clone();
        tokio::spawn(async move {
            let mut transaction = open_append(&pool, event("a", &[tag])).await;
            tokio::time::sleep(WAIT).await;
            append_in_transaction_unless_selected(
                &mut transaction,
                event("a", &[tag]),
                &query(&["never"], &[tag]),
            )
            .await
            .map_err(|error| sqlstate(&error))?;
            commit(transaction).await;
            Ok(())
        })
    };

    report("plain then conditional, different tags", task("t:1"), task("t:2")).await;
    report("plain then conditional, the same tag", task("t:3"), task("t:3")).await;
}

/// Two transactions append with a condition, and then each appends an event
/// with the tag of the other condition
#[sqlx::test(migrations = false)]
async fn deadlock_of_two_transactions_that_append_with_a_condition_and_then_append(
    options: PgPoolOptions,
    connect: PgConnectOptions,
) {
    let pool = pool(options, connect).await;
    let task = |own: &'static str, other: &'static str| {
        let pool = pool.clone();
        tokio::spawn(async move {
            let (mut transaction, _) =
                open_conditional(&pool, event("a", &[own]), &query(&["never"], &[own])).await;
            tokio::time::sleep(WAIT).await;
            append_in_transaction(&mut transaction, event("a", &[other]))
                .await
                .map_err(|error| sqlstate(&error))?;
            commit(transaction).await;
            Ok(())
        })
    };

    report(
        "conditional then plain with the tag of the other",
        task("t:1", "t:2"),
        task("t:2", "t:1"),
    )
    .await;
}
