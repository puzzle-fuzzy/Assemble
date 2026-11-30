#![allow(clippy::pedantic)]

use super::*;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use tokio::sync::oneshot;

const FROM: i64 = 1_795_996_800_000;
const DAY: i64 = 86_400_000;

fn at(value: i64) -> Timestamp {
    Timestamp::from_millis(value).unwrap()
}
fn query() -> Query {
    Query::new(at(FROM), at(FROM + DAY))
}

async fn account(pool: &SqlitePool, id: &str) {
    sqlx::query("INSERT INTO accounts(id,username,display_name,password_hash,created_at) VALUES(?,?,?,'isolated-test-hash',?)")
        .bind(id).bind(id).bind(id).bind(FROM).execute(pool).await.unwrap();
}

async fn schedule(pool: &SqlitePool, id: &str, owner: &str) {
    sqlx::query("INSERT INTO schedules(id,account_id,title,start_at,repeat,status,version,created_by,created_at,updated_at) VALUES(?,?,?,?,'none','upcoming',1,'test',?,?)")
        .bind(id).bind(owner).bind(id).bind(FROM + 1_000).bind(FROM).bind(FROM).execute(pool).await.unwrap();
}

async fn reminder(pool: &SqlitePool, id: &str, owner: &str) {
    sqlx::query("INSERT INTO reminders(id,account_id,title,due_at,status,version,created_by,created_at,updated_at) VALUES(?,?,?,?,'scheduled',1,'test',?,?)")
        .bind(id).bind(owner).bind(id).bind(FROM + 1_000).bind(FROM).bind(FROM).execute(pool).await.unwrap();
}

async fn number(pool: &SqlitePool, owner: &str) -> i64 {
    sqlx::query_scalar("SELECT planner_revision FROM accounts WHERE id=?")
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn upgrading_real_old_schema_preserves_records_and_installs_transactional_change_triggers() {
    let directory = tempfile::tempdir().unwrap();
    let options = SqliteConnectOptions::new()
        .filename(directory.path().join("old.sqlite3"))
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await
        .unwrap();
    let old = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(
            sqlx::migrate!("./migrations")
                .migrations
                .iter()
                .filter(|migration| migration.version < 21)
                .cloned()
                .collect(),
        ),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    old.run(&pool).await.unwrap();
    account(&pool, "owner").await;
    schedule(&pool, "before-upgrade", "owner").await;
    let before: (String, i64, i64, i64) = sqlx::query_as(
        "SELECT title,version,created_at,updated_at FROM schedules WHERE id='before-upgrade'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    assert_eq!(number(&pool, "owner").await, 0);
    let after: (String, i64, i64, i64) = sqlx::query_as(
        "SELECT title,version,created_at,updated_at FROM schedules WHERE id='before-upgrade'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(before, after);
    sqlx::query("UPDATE schedules SET title=title,notes=notes WHERE id='before-upgrade'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(number(&pool, "owner").await, 0, "无实际变化不推进");
    sqlx::query("UPDATE schedules SET notes='changed' WHERE id='before-upgrade'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(number(&pool, "owner").await, 1);
    reminder(&pool, "reminder", "owner").await;
    assert_eq!(number(&pool, "owner").await, 2);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query(
        "UPDATE reminders SET status='fired',version=version+1,updated_at=? WHERE id='reminder'",
    )
    .bind(FROM + 5_000)
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(revision(&mut tx, "owner").await.unwrap().get(), 3);
    tx.rollback().await.unwrap();
    assert_eq!(number(&pool, "owner").await, 2, "业务与修订一起回滚");
    sqlx::query("DELETE FROM schedules WHERE id='before-upgrade'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(number(&pool, "owner").await, 3);
    sqlx::query("DELETE FROM accounts WHERE id='owner'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM reminders")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    pool.close().await;
}

#[tokio::test]
async fn new_accounts_owner_changes_and_revision_exhaustion_never_lose_atomicity() {
    let directory = tempfile::tempdir().unwrap();
    let pool = crate::db::open(directory.path()).await.unwrap();
    account(&pool, "one").await;
    account(&pool, "two").await;
    schedule(&pool, "move", "one").await;
    assert_eq!(
        (number(&pool, "one").await, number(&pool, "two").await),
        (1, 0)
    );
    sqlx::query("UPDATE schedules SET account_id='two' WHERE id='move'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        (number(&pool, "one").await, number(&pool, "two").await),
        (2, 1)
    );
    sqlx::query("UPDATE accounts SET planner_revision=? WHERE id='two'")
        .bind(i64::MAX)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        sqlx::query("UPDATE schedules SET title='must-roll-back' WHERE id='move'")
            .execute(&pool)
            .await
            .is_err()
    );
    assert_eq!(number(&pool, "two").await, i64::MAX);
    let title: String = sqlx::query_scalar("SELECT title FROM schedules WHERE id='move'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(title, "move");
}

#[tokio::test]
async fn a_window_page_reads_its_revision_and_rows_from_the_same_wal_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let pool = crate::db::open(directory.path()).await.unwrap();
    account(&pool, "owner").await;
    schedule(&pool, "schedule-old", "owner").await;
    reminder(&pool, "reminder-old", "owner").await;
    let expected = number(&pool, "owner").await;
    let (captured, ready) = oneshot::channel();
    let (release, paused) = oneshot::channel();
    let reader_pool = pool.clone();
    let reading = tokio::spawn(async move {
        window_page(
            &reader_pool,
            "owner",
            query(),
            &CursorKey::default(),
            async {
                captured.send(()).unwrap();
                paused.await.unwrap();
            },
        )
        .await
        .unwrap()
    });
    ready.await.unwrap();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query("UPDATE schedules SET title='schedule-new',version=2 WHERE id='schedule-old'")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE reminders SET title='reminder-new',version=2 WHERE id='reminder-old'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    release.send(()).unwrap();
    let old = reading.await.unwrap();
    assert_eq!(old.revision.get(), expected);
    assert!(
        matches!(&old.entries[0], Entry::Schedule {schedule,..} if schedule.title == "schedule-old" && schedule.version == 1)
    );
    assert!(
        matches!(&old.entries[1], Entry::Reminder {reminder} if reminder.title == "reminder-old" && reminder.version == 1)
    );
    let fresh = window_page(
        &pool,
        "owner",
        query(),
        &CursorKey::default(),
        std::future::ready(()),
    )
    .await
    .unwrap();
    assert_eq!(fresh.revision.get(), expected + 2);
    assert!(
        matches!(&fresh.entries[0], Entry::Schedule {schedule,..} if schedule.title == "schedule-new")
    );
    assert!(
        matches!(&fresh.entries[1], Entry::Reminder {reminder} if reminder.title == "reminder-new")
    );
}

#[tokio::test]
async fn the_reminder_working_list_also_uses_one_read_transaction() {
    let directory = tempfile::tempdir().unwrap();
    let pool = crate::db::open(directory.path()).await.unwrap();
    account(&pool, "owner").await;
    schedule(&pool, "old", "owner").await;
    let expected = number(&pool, "owner").await;
    let (captured, ready) = oneshot::channel();
    let (release, paused) = oneshot::channel();
    let reader_pool = pool.clone();
    let reading = tokio::spawn(async move {
        super::super::planner_of_after(&reader_pool, "owner", at(FROM), async {
            captured.send(()).unwrap();
            paused.await.unwrap();
        })
        .await
        .unwrap()
    });
    ready.await.unwrap();
    sqlx::query("UPDATE schedules SET title='new',version=2 WHERE id='old'")
        .execute(&pool)
        .await
        .unwrap();
    release.send(()).unwrap();
    let old = reading.await.unwrap();
    assert_eq!(old.revision.get(), expected);
    assert_eq!(old.schedules[0].content.title, "old");
    let fresh = super::super::planner_of(&pool, "owner", at(FROM))
        .await
        .unwrap();
    assert_eq!(fresh.revision.get(), expected + 1);
    assert_eq!(fresh.schedules[0].content.title, "new");
}

#[tokio::test]
async fn query_plans_use_account_time_partial_indexes_and_unhandled_keyset_does_not_sort() {
    let directory = tempfile::tempdir().unwrap();
    let pool = crate::db::open(directory.path()).await.unwrap();
    for (query, index) in [
        (
            "EXPLAIN QUERY PLAN SELECT * FROM reminders WHERE account_id='a' AND due_at>=1 AND due_at<2",
            "reminders_agenda_time",
        ),
        (
            "EXPLAIN QUERY PLAN SELECT * FROM reminders WHERE account_id='a' AND status IN ('scheduled','fired') AND due_at<=9 AND (due_at,id)>(1,'x') ORDER BY due_at,id LIMIT 201",
            "reminders_unhandled_time",
        ),
        (
            "EXPLAIN QUERY PLAN SELECT * FROM schedules WHERE account_id='a' AND repeat='none' AND end_at IS NULL AND start_at>=1 AND start_at<2",
            "schedules_agenda_once_start",
        ),
        (
            "EXPLAIN QUERY PLAN SELECT * FROM schedules WHERE account_id='a' AND repeat='none' AND end_at IS NOT NULL AND end_at>1 AND start_at<2",
            "schedules_agenda_once_end",
        ),
        (
            "EXPLAIN QUERY PLAN SELECT * FROM schedules WHERE account_id='a' AND repeat<>'none' AND start_at<2",
            "schedules_agenda_repeating",
        ),
    ] {
        let rows: Vec<(i64, i64, i64, String)> =
            sqlx::query_as(query).fetch_all(&pool).await.unwrap();
        let plan = rows
            .into_iter()
            .map(|row| row.3)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(plan.contains(index), "{plan}");
        assert!(!plan.contains("USE TEMP B-TREE"), "{plan}");
    }
}

#[tokio::test]
async fn a_valid_late_cursor_cannot_turn_an_exhausted_occurrence_budget_into_a_false_empty_page() {
    let directory = tempfile::tempdir().unwrap();
    let pool = crate::db::open(directory.path()).await.unwrap();
    account(&pool, "owner").await;
    sqlx::query("WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n<300) INSERT INTO schedules(id,account_id,title,start_at,repeat,status,version,created_by,created_at,updated_at) SELECT 'series-'||n,'owner','series',?,'daily','upcoming',1,'test',?,? FROM numbers")
        .bind(FROM).bind(FROM).bind(FROM).execute(&pool).await.unwrap();
    let mut input = Query::new(at(FROM), at(FROM + 366 * DAY));
    input.page_size = 1;
    let revision = Revision::new(number(&pool, "owner").await).unwrap();
    let key = CursorKey::default();
    input.cursor = Some(
        key.encode(
            "owner",
            BoundQuery::Window(input.normalized()),
            revision,
            SortKey {
                at: at(FROM + 366 * DAY - 1),
                kind: EntryKind::Reminder,
                id: "last".into(),
            },
        )
        .unwrap(),
    );
    let error = window_page(&pool, "owner", input, &key, std::future::ready(()))
        .await
        .unwrap_err();
    assert_eq!(error.code, codes::QUERY_TOO_COMPLEX);
}
