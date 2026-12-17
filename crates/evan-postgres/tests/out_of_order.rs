//! The scenarios of the prototype of a reader that stops at a watermark
//!
//! Each test makes appends commit out of the order of their positions, and
//! then reads the log. The last two tests show a reader that skips an event,
//! because it reads the watermark after the snapshot of its read.
#![allow(
    clippy::expect_used,
    clippy::missing_panics_doc,
    clippy::print_stdout,
    missing_docs,
    reason = "The prototype is a throwaway."
)]

use std::time::{Duration, Instant};

use evan::{Event, Kind, Log, Query, QueryItem, Subscription};
use evan_postgres::{Store, TransactionalSubscription, append_in_transaction, migrate};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};

fn event(kind: &str) -> Event {
    Event::builder().kind(kind).payload(b"{}").build()
}

async fn migrated_log(pool: &PgPool) -> Log {
    migrate(pool).await.expect("the migrations should succeed");

    Log::new(Store::new(pool.clone()))
}

async fn open_append(pool: &PgPool, kind: &str) -> Transaction<'static, Postgres> {
    let mut transaction = pool.begin().await.expect("the transaction should begin");
    append_in_transaction(&mut transaction, event(kind))
        .await
        .expect("the append should succeed");

    transaction
}

async fn remaining(subscription: &mut Subscription) -> Vec<String> {
    let mut kinds = Vec::new();
    while let Some(event) = subscription.next().await.expect("next should succeed") {
        kinds.push(event.kind().get().to_owned());
    }

    kinds
}

fn subscription_to(kinds: &[&str]) -> TransactionalSubscription {
    let item = QueryItem::builder()
        .kinds(kinds.iter().copied().map(Kind::new))
        .build();

    TransactionalSubscription::builder()
        .name("reader")
        .query(Query::any_of([item]))
        .build()
}

async fn advance(subscription: &TransactionalSubscription, connection: &mut PgConnection) -> Option<String> {
    subscription
        .advance(connection)
        .await
        .expect("advance should succeed")
        .map(|event| event.kind().get().to_owned())
}

async fn advance_until_none(subscription: &TransactionalSubscription, pool: &PgPool) -> Vec<String> {
    let mut kinds = Vec::new();
    loop {
        let mut transaction = pool.begin().await.expect("the transaction should begin");
        let next = advance(subscription, &mut transaction).await;
        transaction.commit().await.expect("the commit should succeed");
        let Some(kind) = next else {
            return kinds;
        };
        kinds.push(kind);
    }
}

#[sqlx::test(migrations = false)]
async fn advance_in_repeatable_read_after_a_statement_skips_an_event(pool: PgPool) {
    let _log = migrated_log(&pool).await;
    let subscription = subscription_to(&["first", "second"]);
    let first = open_append(&pool, "first").await;
    open_append(&pool, "second")
        .await
        .commit()
        .await
        .expect("the commit should succeed");
    let mut reader = pool
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ")
        .await
        .expect("the transaction should begin");
    sqlx::query("SELECT count(*) FROM evan_events")
        .execute(&mut *reader)
        .await
        .expect("the statement should succeed");
    first.commit().await.expect("the commit should succeed");

    let mut kinds = Vec::new();
    kinds.extend(advance(&subscription, &mut reader).await);
    reader.commit().await.expect("the commit should succeed");
    kinds.extend(advance_until_none(&subscription, &pool).await);

    assert_eq!(kinds, ["second"]);
}

#[sqlx::test(migrations = false)]
async fn advance_with_commits_in_reverse_order_returns_the_events_in_the_order_of_positions(
    pool: PgPool,
) {
    let _log = migrated_log(&pool).await;
    let subscription = subscription_to(&["first", "second"]);
    let first = open_append(&pool, "first").await;
    open_append(&pool, "second")
        .await
        .commit()
        .await
        .expect("the commit should succeed");

    let before = advance_until_none(&subscription, &pool).await;
    first.commit().await.expect("the commit should succeed");
    let after = advance_until_none(&subscription, &pool).await;

    assert_eq!(
        (before, after),
        (Vec::new(), vec!["first".to_owned(), "second".to_owned()])
    );
}

#[sqlx::test(migrations = false)]
async fn next_while_an_append_stays_open_returns_no_event_until_its_commit(pool: PgPool) {
    let log = migrated_log(&pool).await;
    let mut reader = log.subscribe("reader");
    let open = open_append(&pool, "open").await;
    let opened = Instant::now();

    let started = Instant::now();
    for _ in 0..20 {
        log.append(event("later"))
            .await
            .expect("the append should succeed");
    }
    let appended = started.elapsed();
    let mut during = Vec::new();
    while opened.elapsed() < Duration::from_secs(2) {
        during.extend(remaining(&mut reader).await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    open.commit().await.expect("the commit should succeed");
    let committed = Instant::now();
    let after = remaining(&mut reader).await;
    println!(
        "20 appends beside the open append took {:.1} ms; the reader got its first event {:.1} ms after the commit",
        appended.as_secs_f64() * 1000.0,
        committed.elapsed().as_secs_f64() * 1000.0
    );

    let mut expected = vec!["open".to_owned()];
    expected.extend(std::iter::repeat_n("later".to_owned(), 20));
    assert_eq!((during, after), (Vec::new(), expected));
}

#[sqlx::test(migrations = false)]
async fn next_with_a_rolled_back_append_returns_the_later_event_after_the_rollback(pool: PgPool) {
    let log = migrated_log(&pool).await;
    let mut reader = log.subscribe("reader");
    let first = open_append(&pool, "first").await;
    open_append(&pool, "second")
        .await
        .commit()
        .await
        .expect("the commit should succeed");

    let before = remaining(&mut reader).await;
    first.rollback().await.expect("the rollback should succeed");
    let after = remaining(&mut reader).await;

    assert_eq!((before, after), (Vec::new(), vec!["second".to_owned()]));
}

#[sqlx::test(migrations = false)]
async fn next_with_commits_in_reverse_order_returns_the_events_in_the_order_of_positions(
    pool: PgPool,
) {
    let log = migrated_log(&pool).await;
    let mut reader = log.subscribe("reader");
    let first = open_append(&pool, "first").await;
    open_append(&pool, "second")
        .await
        .commit()
        .await
        .expect("the commit should succeed");

    let before = remaining(&mut reader).await;
    first.commit().await.expect("the commit should succeed");
    let after = remaining(&mut reader).await;

    assert_eq!(
        (before, after),
        (Vec::new(), vec!["first".to_owned(), "second".to_owned()])
    );
}

#[sqlx::test(migrations = false)]
async fn read_with_the_watermark_in_the_same_statement_skips_an_event(pool: PgPool) {
    let _log = migrated_log(&pool).await;
    let first = open_append(&pool, "first").await;
    open_append(&pool, "second")
        .await
        .commit()
        .await
        .expect("the commit should succeed");

    let reader = pool.clone();
    let read = tokio::spawn(async move {
        sqlx::query_scalar::<_, String>(
            "SELECT kind FROM evan_events
             WHERE position > 0
               AND position <= (SELECT evan_watermark() FROM pg_sleep(1))
             ORDER BY position LIMIT 1",
        )
        .fetch_optional(&reader)
        .await
        .expect("the read should succeed")
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    first.commit().await.expect("the commit should succeed");
    let next = read.await.expect("the read should finish");

    assert_eq!(next.as_deref(), Some("second"));
}
