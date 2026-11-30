//! 时间窗与到点未处理走真实 HTTP；结果只来自当前账户，查询不推进通知或业务状态。
#![allow(clippy::pedantic)]

mod common;

use assemble_protocol::agenda::{Entry, Kind, Order, Page, Query, UnresolvedPage, UnresolvedQuery};
use assemble_protocol::device::NewDevice;
use assemble_protocol::error::{ApiErrorBody, codes};
use assemble_protocol::primitives::to_hex;
use assemble_protocol::primitives::{Platform, Timestamp};
use assemble_protocol::schedule::{Planner, ReminderStatus};
use common::*;
use reqwest::{Client, StatusCode};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

const FROM: i64 = 1_795_996_800_000;
const DAY: i64 = 86_400_000;
fn at(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis).unwrap()
}
fn window() -> Query {
    Query::new(at(FROM), at(FROM + 3 * DAY))
}

async fn owner(fixture: &Fixture, pc: &Registered) -> String {
    sqlx::query_scalar("SELECT account_id FROM devices WHERE id=?")
        .bind(&pc.device.id)
        .fetch_one(&fixture.server.state.pool)
        .await
        .unwrap()
}

async fn reminders(
    pool: &SqlitePool,
    owner: &str,
    prefix: &str,
    first: i64,
    count: i64,
    status: &str,
) {
    sqlx::query("WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n<?) INSERT INTO reminders(id,account_id,title,due_at,notes,status,version,created_by,created_at,updated_at) SELECT ?||printf('%04d',n),?,?||printf('%04d',n),?+n*1000,'private notes',?,1,'test',?,? FROM numbers")
        .bind(count).bind(prefix).bind(owner).bind(prefix).bind(first).bind(status).bind(FROM).bind(FROM).execute(pool).await.unwrap();
}

async fn schedule(
    pool: &SqlitePool,
    owner: &str,
    id: &str,
    start: i64,
    end: Option<i64>,
    repeat: &str,
) {
    sqlx::query("INSERT INTO schedules(id,account_id,title,start_at,end_at,repeat,status,version,created_by,created_at,updated_at) VALUES(?,?,?,?,?,?,'done',1,'test',?,?)")
        .bind(id).bind(owner).bind(id).bind(start).bind(end).bind(repeat).bind(FROM).bind(FROM).execute(pool).await.unwrap();
}

async fn page(fixture: &Fixture, pc: &Registered, input: &Query) -> Page {
    Client::new()
        .get(fixture.server.origin.join("/v1/planner/agenda"))
        .bearer_auth(pc.token.expose())
        .query(input)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn all(fixture: &Fixture, pc: &Registered, mut input: Query) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut revision = None;
    for _ in 0..100 {
        let current = page(fixture, pc, &input).await;
        assert_eq!(current.query, input.normalized());
        assert!(current.entries.len() <= usize::from(input.page_size));
        if let Some(revision) = revision {
            assert_eq!(current.revision, revision);
        }
        revision = Some(current.revision);
        entries.extend(current.entries);
        let Some(cursor) = current.next_cursor else {
            return entries;
        };
        input.cursor = Some(cursor);
    }
    panic!("pagination did not terminate");
}

async fn api_error(
    request: reqwest::RequestBuilder,
    status: StatusCode,
    code: &str,
) -> ApiErrorBody {
    let response = request.send().await.unwrap();
    assert_eq!(response.status(), status);
    let body: ApiErrorBody = response.json().await.unwrap();
    assert_eq!(body.error.code, code);
    body
}

#[tokio::test]
async fn exact_page_boundaries_and_more_than_five_hundred_mixed_entries_keep_stable_both_way_order()
{
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let owner = owner(&fixture, &pc).await;
    let pool = &fixture.server.state.pool;
    reminders(pool, &owner, "first-", FROM, 200, "scheduled").await;
    let mut input = window();
    input.kind = Kind::Reminder;
    input.page_size = 200;
    let exact = page(&fixture, &pc, &input).await;
    assert_eq!(exact.entries.len(), 200);
    assert!(exact.next_cursor.is_none());
    reminders(pool, &owner, "one-more-", FROM + DAY, 1, "cancelled").await;
    let first = page(&fixture, &pc, &input).await;
    assert_eq!(first.entries.len(), 200);
    input.cursor = first.next_cursor;
    assert!(input.cursor.is_some());
    let final_page = page(&fixture, &pc, &input).await;
    assert_eq!(final_page.entries.len(), 1);
    assert!(final_page.next_cursor.is_none());

    reminders(pool, &owner, "extra-", FROM, 402, "fired").await;
    schedule(pool, &owner, "tie-a", FROM + 1_000, None, "none").await;
    schedule(pool, &owner, "tie-b", FROM + 1_000, None, "none").await;
    schedule(pool, &owner, "daily", FROM + 2_000, None, "daily").await;
    schedule(
        pool,
        &owner,
        "crosses-start",
        FROM - DAY,
        Some(FROM + 5_000),
        "none",
    )
    .await;
    schedule(
        pool,
        &owner,
        "ends-at-start",
        FROM - DAY,
        Some(FROM),
        "none",
    )
    .await;
    schedule(
        pool,
        &owner,
        "starts-at-until",
        FROM + 3 * DAY,
        None,
        "none",
    )
    .await;
    let mut input = window();
    input.page_size = 73;
    let ascending = all(&fixture, &pc, input.clone()).await;
    assert_eq!(ascending.len(), 609);
    let keys = ascending.iter().map(Entry::sort_key).collect::<Vec<_>>();
    assert!(keys.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(keys[0].id, "crosses-start");
    assert_eq!(keys[0].at, at(FROM - DAY), "真实开始时间不裁成窗口起点");
    let ties = keys
        .iter()
        .filter(|key| key.at == at(FROM + 1_000))
        .map(|key| key.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ties, ["tie-a", "tie-b", "extra-0001", "first-0001"]);
    assert_eq!(keys.iter().filter(|key| key.id == "daily").count(), 3);
    assert!(
        !keys
            .iter()
            .any(|key| key.id == "ends-at-start" || key.id == "starts-at-until")
    );
    assert!(
        !serde_json::to_string(&ascending)
            .unwrap()
            .contains("private notes")
    );
    input.order = Order::Desc;
    let descending = all(&fixture, &pc, input).await;
    assert_eq!(descending.into_iter().rev().collect::<Vec<_>>(), ascending);
}

async fn other_device(fixture: &Fixture) -> assemble_store::secret::SecretString {
    let pool = &fixture.server.state.pool;
    sqlx::query("INSERT INTO accounts(id,username,display_name,password_hash,created_at,email,email_verified_at) VALUES('other','other','Other','test-hash',?,'other@example.test',1)")
        .bind(FROM).execute(pool).await.unwrap();
    let token = assemble_server::secrets::random_token().unwrap();
    assemble_server::devices::register(
        pool,
        "other",
        &NewDevice {
            name: "Other".into(),
            platform: Platform::Ios,
        },
        &assemble_server::secrets::token_digest(token.expose()),
    )
    .await
    .unwrap();
    token
}

#[tokio::test]
async fn cursors_bind_owner_normalized_query_and_revision_and_notification_reads_do_not_invalidate_them()
 {
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let owner = owner(&fixture, &pc).await;
    let pool = &fixture.server.state.pool;
    reminders(pool, &owner, "entry-", FROM, 3, "scheduled").await;
    let mut input = window();
    input.page_size = 1;
    let first = page(&fixture, &pc, &input).await;
    input.cursor = first.next_cursor;
    let url = fixture.server.origin.join("/v1/planner/agenda");
    let http = Client::new();
    api_error(
        http.get(url.clone()).query(&input),
        StatusCode::UNAUTHORIZED,
        codes::UNAUTHORIZED,
    )
    .await;
    let other = other_device(&fixture).await;
    api_error(
        http.get(url.clone())
            .bearer_auth(other.expose())
            .query(&input),
        StatusCode::BAD_REQUEST,
        codes::INVALID_CURSOR,
    )
    .await;
    let mut changed = input.clone();
    changed.page_size = 2;
    api_error(
        http.get(url.clone())
            .bearer_auth(pc.token.expose())
            .query(&changed),
        StatusCode::BAD_REQUEST,
        codes::INVALID_CURSOR,
    )
    .await;
    changed = input.clone();
    changed.reminder_status = Some(ReminderStatus::Scheduled);
    api_error(
        http.get(url.clone())
            .bearer_auth(pc.token.expose())
            .query(&changed),
        StatusCode::BAD_REQUEST,
        codes::INVALID_CURSOR,
    )
    .await;
    changed = input.clone();
    changed.cursor = Some("invalid.cursor".into());
    let invalid = api_error(
        http.get(url.clone())
            .bearer_auth(pc.token.expose())
            .query(&changed),
        StatusCode::BAD_REQUEST,
        codes::INVALID_CURSOR,
    )
    .await;
    assert!(!invalid.error.message.contains("invalid.cursor"));
    for query in [
        vec![("until", "2026-12-01T00:00:00Z")],
        vec![
            ("from", "2026-11-30T00:00:00"),
            ("until", "2026-12-01T00:00:00Z"),
        ],
        vec![
            ("from", "2026-11-30T00:00:00Z"),
            ("until", "2026-12-01T00:00:00Z"),
            ("kind", "private-value"),
        ],
    ] {
        let invalid = api_error(
            http.get(url.clone())
                .bearer_auth(pc.token.expose())
                .query(&query),
            StatusCode::BAD_REQUEST,
            codes::INVALID_REQUEST,
        )
        .await;
        assert!(!invalid.error.message.contains("private-value"));
    }

    sqlx::query("INSERT INTO notifications(id,account_id,kind,title,reminder_id,raised_at) VALUES('unread',?,'reminder','not an agenda row','entry-0001',?)").bind(&owner).bind(Timestamp::now().as_millis()).execute(pool).await.unwrap();
    let before: Planner = pc.planner(&pc.options()).await.unwrap();
    assert_eq!(before.revision, first.revision);
    assert_eq!(before.notifications.len(), 1);
    pc.mark_all_notifications_read(&pc.options()).await.unwrap();
    let after: Planner = pc.planner(&pc.options()).await.unwrap();
    assert_eq!(after.revision, first.revision);
    assert!(after.notifications.is_empty());
    assert_eq!(page(&fixture, &pc, &input).await.entries.len(), 1);
    sqlx::query("UPDATE reminders SET title='changed',version=version+1 WHERE id='entry-0002'")
        .execute(pool)
        .await
        .unwrap();
    api_error(
        http.get(url).bearer_auth(pc.token.expose()).query(&input),
        StatusCode::CONFLICT,
        codes::QUERY_STALE,
    )
    .await;
}

#[tokio::test]
async fn old_scheduled_and_fired_unhandled_reminders_page_without_ticking_or_reading_notifications()
{
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let owner = owner(&fixture, &pc).await;
    let pool = &fixture.server.state.pool;
    let old = FROM - 1000 * DAY;
    reminders(pool, &owner, "scheduled-", old, 301, "scheduled").await;
    reminders(pool, &owner, "fired-", old, 201, "fired").await;
    reminders(pool, &owner, "dismissed-", old, 2, "dismissed").await;
    reminders(pool, &owner, "cancelled-", old, 2, "cancelled").await;
    reminders(pool, &owner, "future-", FROM + DAY, 2, "scheduled").await;
    let before: Vec<(String, String, i64, i64)> =
        sqlx::query_as("SELECT id,status,version,updated_at FROM reminders ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    let mut events = fixture.server.state.hub.subscribe(&owner);
    let url = fixture
        .server
        .origin
        .join("/v1/planner/unhandled-reminders");
    let mut input = UnresolvedQuery::new(at(FROM));
    input.page_size = 83;
    let mut found = Vec::new();
    loop {
        let page: UnresolvedPage = Client::new()
            .get(url.clone())
            .bearer_auth(pc.token.expose())
            .query(&input)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(page.query, input.normalized());
        assert!(page.entries.len() <= 83);
        found.extend(page.entries);
        let Some(cursor) = page.next_cursor else {
            break;
        };
        input.cursor = Some(cursor);
        assert!(found.len() < 600, "游标必须持续前进");
    }
    assert_eq!(found.len(), 502);
    assert!(found.iter().any(|row| row.id == "scheduled-0301"));
    assert!(found.iter().all(|row| matches!(
        row.status,
        ReminderStatus::Scheduled | ReminderStatus::Fired
    )));
    assert!(
        found
            .windows(2)
            .all(|pair| (pair[0].due_at, &pair[0].id) < (pair[1].due_at, &pair[1].id))
    );
    let after: Vec<(String, String, i64, i64)> =
        sqlx::query_as("SELECT id,status,version,updated_at FROM reminders ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(before, after);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notifications")
            .fetch_one(pool)
            .await
            .unwrap(),
        0
    );
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
}

#[tokio::test]
async fn candidate_budget_is_an_explicit_error_even_when_the_first_output_page_would_fit() {
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let owner = owner(&fixture, &pc).await;
    reminders(
        &fixture.server.state.pool,
        &owner,
        "many-",
        FROM,
        10_001,
        "scheduled",
    )
    .await;
    let mut input = window();
    input.page_size = 1;
    api_error(
        Client::new()
            .get(fixture.server.origin.join("/v1/planner/agenda"))
            .bearer_auth(pc.token.expose())
            .query(&input),
        StatusCode::UNPROCESSABLE_ENTITY,
        codes::QUERY_TOO_COMPLEX,
    )
    .await;
}

#[tokio::test]
async fn actual_tick_advances_revision_for_reminder_status_but_not_notification_only_changes() {
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let owner = owner(&fixture, &pc).await;
    let pool = &fixture.server.state.pool;
    reminders(pool, &owner, "due-", FROM - 1_000, 1, "scheduled").await;
    sqlx::query("INSERT INTO schedules(id,account_id,title,start_at,end_at,repeat,remind_before,status,version,created_by,created_at,updated_at) VALUES('due-schedule',?,'due',?,?,'none',1,'upcoming',1,'test',?,?)")
        .bind(&owner).bind(FROM + 30_000).bind(FROM + DAY).bind(FROM).bind(FROM).execute(pool).await.unwrap();
    let before = page(&fixture, &pc, &window()).await.revision;
    let report = assemble_server::planner::tick::run_once(&fixture.server.state, at(FROM))
        .await
        .unwrap();
    assert_eq!(report.reminders_fired, 1);
    assert_eq!(report.schedule_notifications, 1);
    assert_eq!(
        page(&fixture, &pc, &window()).await.revision.get(),
        before.get() + 1
    );
    let second = assemble_server::planner::tick::run_once(&fixture.server.state, at(FROM))
        .await
        .unwrap();
    assert_eq!(second.reminders_fired, 0);
    assert_eq!(second.schedule_notifications, 0);
    assert_eq!(
        page(&fixture, &pc, &window()).await.revision.get(),
        before.get() + 1
    );
}

#[tokio::test]
async fn maintenance_import_and_its_idempotent_replay_share_the_transactional_revision_contract() {
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let before = page(&fixture, &pc, &window()).await.revision;
    let directory = tempfile::tempdir().unwrap();
    // 这是受限的 Jarvis 来源回执；只写隔离夹具，不访问这个历史来源地址。
    let archive = serde_json::json!({
        "version":1,"sourceOrigin":"https://jarvis.yxswy.com","sourceAccountId":"source-owner",
        "records":[
            {"id":"schedule","resource":"schedules","version":4,"createdAt":FROM-1000,"updatedAt":FROM,"data":{"title":"旧日程","startAt":at(FROM+1000),"repeat":"none","status":"upcoming"}},
            {"id":"reminder","resource":"reminders","version":3,"createdAt":FROM-1000,"updatedAt":FROM,"data":{"title":"旧提醒","dueAt":at(FROM+2000),"timezone":"Asia/Shanghai","status":"scheduled"}}
        ],"navigation":[],"baselines":[],"occurrences":[]
    });
    let bytes = serde_json::to_vec(&archive).unwrap();
    tokio::fs::write(
        directory.path().join("archive.sha256"),
        to_hex(&Sha256::digest(&bytes)),
    )
    .await
    .unwrap();
    tokio::fs::write(directory.path().join("archive.json"), bytes)
        .await
        .unwrap();
    let report = assemble_server::planner::archive::import(
        &fixture.server.state.pool,
        directory.path(),
        EMAIL,
    )
    .await
    .unwrap();
    assert!(!report.already_imported);
    let imported = page(&fixture, &pc, &window()).await;
    assert_eq!(imported.revision.get(), before.get() + 2);
    assert_eq!(imported.entries.len(), 2);
    let replay = assemble_server::planner::archive::import(
        &fixture.server.state.pool,
        directory.path(),
        EMAIL,
    )
    .await
    .unwrap();
    assert!(replay.already_imported);
    assert_eq!(
        page(&fixture, &pc, &window()).await.revision,
        imported.revision
    );
}
