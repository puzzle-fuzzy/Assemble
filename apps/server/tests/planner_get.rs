//! 按标识读取走真实 HTTP：账户隔离、历史记录与工作名单裁剪不能改变单条读取的含义。

#![allow(clippy::pedantic)]

mod common;

use assemble_protocol::device::NewDevice;
use assemble_protocol::error::{ApiErrorBody, codes};
use assemble_protocol::primitives::{Platform, Timestamp};
use assemble_protocol::schedule::{
    Location, Reminder, ReminderContent, ReminderStatus, Repeat, Schedule, ScheduleContent,
    ScheduleStatus,
};
use assemble_server::planner::{LISTING_LIMIT, spelling};
use assemble_store::secret::SecretString;
use common::*;
use reqwest::{Client, StatusCode};
use sqlx::SqlitePool;

const DAY: i64 = 86_400_000;

fn time(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis).unwrap()
}

fn schedule_content(start: Timestamp) -> ScheduleContent {
    ScheduleContent {
        title: "带完整内容的日程".into(),
        location: Some(Location {
            label: "车站".into(),
            address: "测试路一号".into(),
        }),
        start_at: start.into(),
        end_at: Some(time(start.as_millis() + 3_600_000)),
        repeat: Repeat::None,
        repeat_until: None,
        remind_before: Some(15),
        notes: Some("第一行\n第二行".into()),
    }
}

async fn owner_id(fixture: &Fixture, pc: &Registered) -> String {
    sqlx::query_scalar("SELECT account_id FROM devices WHERE id = ?")
        .bind(&pc.device.id)
        .fetch_one(&fixture.server.state.pool)
        .await
        .unwrap()
}

async fn read<T: serde::de::DeserializeOwned>(fixture: &Fixture, pc: &Registered, path: &str) -> T {
    Client::new()
        .get(fixture.server.origin.join(path))
        .bearer_auth(pc.token.expose())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn error(request: reqwest::RequestBuilder, status: StatusCode, code: &str) -> ApiErrorBody {
    let response = request.send().await.unwrap();
    assert_eq!(response.status(), status);
    let body: ApiErrorBody = response.json().await.unwrap();
    assert_eq!(body.error.code, code);
    body
}

async fn foreign_token(fixture: &Fixture) -> SecretString {
    let pool = &fixture.server.state.pool;
    let account = assemble_server::accounts::create(
        pool,
        "stranger",
        "其他账户",
        SecretString::new("another-long-enough-password"),
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE accounts SET email = 'stranger@example.test', email_verified_at = 1 WHERE id = ?",
    )
    .bind(&account.id)
    .execute(pool)
    .await
    .unwrap();
    let token = assemble_server::secrets::random_token().unwrap();
    assemble_server::devices::register(
        pool,
        &account.id,
        &NewDevice {
            name: "其他账户的设备".into(),
            platform: Platform::Ios,
        },
        &assemble_server::secrets::token_digest(token.expose()),
    )
    .await
    .unwrap();
    token
}

#[tokio::test]
async fn by_id_requires_a_live_device_and_never_reveals_foreign_missing_or_deleted_records() {
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let schedule = pc
        .create_schedule(
            &schedule_content(time(Timestamp::now().as_millis() + DAY)),
            None,
            &pc.options(),
        )
        .await
        .unwrap();
    let reminder = pc
        .create_reminder(
            &ReminderContent {
                title: "完整的提醒".into(),
                due_at: time(Timestamp::now().as_millis() + DAY),
                notes: Some("私有备注".into()),
            },
            None,
            &pc.options(),
        )
        .await
        .unwrap();
    let schedule_path = format!("/v1/schedules/{}", schedule.id);
    let reminder_path = format!("/v1/reminders/{}", reminder.id);
    assert_eq!(
        read::<Schedule>(&fixture, &pc, &schedule_path).await,
        schedule
    );
    assert_eq!(
        read::<Reminder>(&fixture, &pc, &reminder_path).await,
        reminder
    );
    let stranger = foreign_token(&fixture).await;
    let http = Client::new();
    for (resource, path) in [("schedules", &schedule_path), ("reminders", &reminder_path)] {
        error(
            http.get(fixture.server.origin.join(path)),
            StatusCode::UNAUTHORIZED,
            codes::UNAUTHORIZED,
        )
        .await;
        error(
            fixture.browser.get(path),
            StatusCode::UNAUTHORIZED,
            codes::UNAUTHORIZED,
        )
        .await;
        error(
            http.get(fixture.server.origin.join(path))
                .bearer_auth("not-a-device-token"),
            StatusCode::UNAUTHORIZED,
            codes::UNAUTHORIZED,
        )
        .await;
        let missing = error(
            http.get(
                fixture
                    .server
                    .origin
                    .join(&format!("/v1/{resource}/unknown")),
            )
            .bearer_auth(pc.token.expose()),
            StatusCode::NOT_FOUND,
            codes::NOT_FOUND,
        )
        .await;
        let foreign = error(
            http.get(fixture.server.origin.join(path))
                .bearer_auth(stranger.expose()),
            StatusCode::NOT_FOUND,
            codes::NOT_FOUND,
        )
        .await;
        assert_eq!(foreign, missing, "不存在与其他账户的回答必须相同");
    }

    pc.delete_schedule(&schedule.id, schedule.version, &pc.options())
        .await
        .unwrap();
    pc.delete_reminder(&reminder.id, reminder.version, &pc.options())
        .await
        .unwrap();
    for path in [&schedule_path, &reminder_path] {
        error(
            http.get(fixture.server.origin.join(path))
                .bearer_auth(pc.token.expose()),
            StatusCode::NOT_FOUND,
            codes::NOT_FOUND,
        )
        .await;
    }
    let account = owner_id(&fixture, &pc).await;
    sqlx::query("UPDATE accounts SET suspended_at = ? WHERE id = ?")
        .bind(Timestamp::now().as_millis())
        .bind(&account)
        .execute(&fixture.server.state.pool)
        .await
        .unwrap();
    for path in [&schedule_path, &reminder_path] {
        error(
            http.get(fixture.server.origin.join(path))
                .bearer_auth(pc.token.expose()),
            StatusCode::UNAUTHORIZED,
            codes::UNAUTHORIZED,
        )
        .await;
    }
    sqlx::query("UPDATE accounts SET suspended_at = NULL WHERE id = ?")
        .bind(&account)
        .execute(&fixture.server.state.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM devices WHERE id = ?")
        .bind(&pc.device.id)
        .execute(&fixture.server.state.pool)
        .await
        .unwrap();
    for path in [&schedule_path, &reminder_path] {
        error(
            http.get(fixture.server.origin.join(path))
                .bearer_auth(pc.token.expose()),
            StatusCode::UNAUTHORIZED,
            codes::UNAUTHORIZED,
        )
        .await;
    }
}

async fn seed_schedule(
    pool: &SqlitePool,
    account: &str,
    id: &str,
    status: ScheduleStatus,
    start: i64,
    updated: i64,
) -> Schedule {
    let content = schedule_content(time(start));
    sqlx::query("INSERT INTO schedules (id,account_id,title,location_label,location_address,start_at,end_at,repeat,repeat_until,remind_before,notes,status,version,created_by,created_at,updated_at) VALUES (?,?,?,'车站','测试路一号',?,?,'none',NULL,15,?,?,11,'原始设备',?,?)")
        .bind(id).bind(account).bind(&content.title).bind(start).bind(content.end_at.map(Timestamp::as_millis))
        .bind(&content.notes).bind(spelling(&status)).bind(updated - 5_000).bind(updated).execute(pool).await.unwrap();
    Schedule {
        participants: Vec::new(),
        id: id.into(),
        version: 11,
        status,
        created_by: "原始设备".into(),
        created_at: time(updated - 5_000),
        updated_at: time(updated),
        content,
    }
}

async fn seed_reminder(
    pool: &SqlitePool,
    account: &str,
    id: &str,
    status: ReminderStatus,
    due: i64,
    updated: i64,
) -> Reminder {
    let content = ReminderContent {
        title: "历史提醒".into(),
        due_at: time(due),
        notes: Some("仍能读到的备注".into()),
    };
    sqlx::query("INSERT INTO reminders (id,account_id,title,due_at,notes,status,version,created_by,created_at,updated_at) VALUES (?,?,?,?,?,?,17,'原始设备',?,?)")
        .bind(id).bind(account).bind(&content.title).bind(due).bind(&content.notes).bind(spelling(&status))
        .bind(updated - 5_000).bind(updated).execute(pool).await.unwrap();
    Reminder {
        id: id.into(),
        version: 17,
        status,
        created_by: "原始设备".into(),
        created_at: time(updated - 5_000),
        updated_at: time(updated),
        content,
    }
}

#[tokio::test]
async fn every_record_state_is_readable_even_outside_the_working_lists_recent_window() {
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let account = owner_id(&fixture, &pc).await;
    let pool = &fixture.server.state.pool;
    let old = Timestamp::now().as_millis() - 90 * DAY;
    for (id, status) in [
        ("old-upcoming", ScheduleStatus::Upcoming),
        ("old-done", ScheduleStatus::Done),
        ("old-cancelled", ScheduleStatus::Cancelled),
    ] {
        let expected = seed_schedule(pool, &account, id, status, old, old).await;
        assert_eq!(
            read::<Schedule>(&fixture, &pc, &format!("/v1/schedules/{id}")).await,
            expected
        );
    }
    for (id, status) in [
        ("old-scheduled", ReminderStatus::Scheduled),
        ("old-fired", ReminderStatus::Fired),
        ("old-dismissed", ReminderStatus::Dismissed),
        ("old-cancelled", ReminderStatus::Cancelled),
    ] {
        let expected = seed_reminder(pool, &account, id, status, old, old).await;
        assert_eq!(
            read::<Reminder>(&fixture, &pc, &format!("/v1/reminders/{id}")).await,
            expected
        );
    }
    let list = pc.planner(&pc.options()).await.unwrap();
    assert!(list.schedules.is_empty());
    assert_eq!(
        list.reminders
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec!["old-scheduled"]
    );
}

#[tokio::test]
async fn the_record_after_the_five_hundred_row_cutoff_can_still_be_read_by_id() {
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let account = owner_id(&fixture, &pc).await;
    let pool = &fixture.server.state.pool;
    let soon = Timestamp::now().as_millis() + DAY;
    sqlx::query("WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n < ?) INSERT INTO schedules (id,account_id,title,start_at,repeat,status,version,created_by,created_at,updated_at) SELECT 'schedule-' || n,?,'日程',?+n,'none','upcoming',3,'原始设备',?,? FROM numbers")
        .bind(LISTING_LIMIT + 1).bind(&account).bind(soon).bind(soon - DAY).bind(soon - DAY).execute(pool).await.unwrap();
    sqlx::query("WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n < ?) INSERT INTO reminders (id,account_id,title,due_at,status,version,created_by,created_at,updated_at) SELECT 'reminder-' || n,?,'提醒',?+n,'scheduled',5,'原始设备',?,? FROM numbers")
        .bind(LISTING_LIMIT + 1).bind(&account).bind(soon).bind(soon - DAY).bind(soon - DAY).execute(pool).await.unwrap();
    let list = pc.planner(&pc.options()).await.unwrap();
    assert_eq!(i64::try_from(list.schedules.len()).unwrap(), LISTING_LIMIT);
    assert_eq!(i64::try_from(list.reminders.len()).unwrap(), LISTING_LIMIT);
    let schedule_id = format!("schedule-{}", LISTING_LIMIT + 1);
    let reminder_id = format!("reminder-{}", LISTING_LIMIT + 1);
    assert!(!list.schedules.iter().any(|row| row.id == schedule_id));
    assert!(!list.reminders.iter().any(|row| row.id == reminder_id));
    let schedule: Schedule = read(&fixture, &pc, &format!("/v1/schedules/{schedule_id}")).await;
    let reminder: Reminder = read(&fixture, &pc, &format!("/v1/reminders/{reminder_id}")).await;
    assert_eq!(
        (schedule.id, schedule.version, schedule.content.start_at),
        (schedule_id, 3, time(soon + LISTING_LIMIT + 1).into())
    );
    assert_eq!(
        (reminder.id, reminder.version, reminder.content.due_at),
        (reminder_id, 5, time(soon + LISTING_LIMIT + 1))
    );
}

/// 比较全部业务列，连旧通知标记、版本、时间与幂等/审计记录也不允许因为读取而变化。
async fn persisted(pool: &SqlitePool) -> Vec<Vec<String>> {
    let mut tables = Vec::new();
    for query in [
        "SELECT json_array(id,account_id,title,location_label,location_address,start_at,end_at,repeat,repeat_until,remind_before,notes,status,version,created_by,created_at,updated_at) FROM schedules ORDER BY id",
        "SELECT json_array(id,account_id,title,due_at,notes,status,version,created_by,created_at,updated_at) FROM reminders ORDER BY id",
        "SELECT json_array(id,account_id,kind,title,body,schedule_id,reminder_id,occurrence_at,raised_at,read_at,invalidated_at) FROM notifications ORDER BY id",
        "SELECT json_array(account_id,key,resource,resource_id) FROM planner_mutations ORDER BY account_id,key",
        "SELECT json_array(id,account_id,device_id,action,target,created_at) FROM audit_log ORDER BY id",
        "SELECT json_array(id,account_id,name,platform,created_at,last_seen_at) FROM devices ORDER BY id",
        "SELECT json_array(account_id,resource,resource_id,locations) FROM record_locations ORDER BY account_id,resource,resource_id",
        "SELECT json_array(account_id,schedule_id,skip_through_at) FROM planner_import_baselines ORDER BY account_id,schedule_id",
    ] {
        tables.push(sqlx::query_scalar(query).fetch_all(pool).await.unwrap());
    }
    tables
}

#[tokio::test]
async fn repeated_gets_do_not_tick_read_invalidate_publish_or_write_any_planner_metadata() {
    let fixture = fixture().await;
    let pc = register(&fixture, 'p', "本机", Platform::Macos).await;
    let account = owner_id(&fixture, &pc).await;
    let pool = &fixture.server.state.pool;
    let now = Timestamp::now().as_millis();
    let schedule = seed_schedule(
        pool,
        &account,
        "due-schedule",
        ScheduleStatus::Upcoming,
        now + 14 * 60_000,
        now - DAY,
    )
    .await;
    let reminder = seed_reminder(
        pool,
        &account,
        "due-reminder",
        ReminderStatus::Scheduled,
        now - 1_000,
        now - DAY,
    )
    .await;
    sqlx::query("INSERT INTO notifications (id,account_id,kind,title,body,schedule_id,reminder_id,occurrence_at,raised_at,read_at,invalidated_at) VALUES ('schedule-note',?,'schedule','未读日程','原始正文',?,NULL,?,?,NULL,NULL),('reminder-note',?,'reminder','未读提醒',NULL,NULL,?,NULL,?,NULL,NULL),('old-read-note',?,'reminder','旧通知',NULL,NULL,?,NULL,?,?,?)")
        .bind(&account).bind(&schedule.id).bind(schedule.content.start_at.as_millis()).bind(now)
        .bind(&account).bind(&reminder.id).bind(now)
        .bind(&account).bind(&reminder.id).bind(now - DAY).bind(now - 1_000).bind(now - 500)
        .execute(pool).await.unwrap();
    sqlx::query("INSERT INTO planner_mutations (account_id,key,resource,resource_id) VALUES (?,'original-key','schedule',?)")
        .bind(&account).bind(&schedule.id).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO record_locations (account_id,resource,resource_id,locations) VALUES (?,'schedule',?,'[{\"label\":\"保留绑定\",\"address\":\"测试路2号\"}]')")
        .bind(&account).bind(&schedule.id).execute(pool).await.unwrap();
    sqlx::query("INSERT INTO planner_import_baselines (account_id,schedule_id,skip_through_at) VALUES (?,?,?)")
        .bind(&account).bind(&schedule.id).bind(now - DAY).execute(pool).await.unwrap();
    let mut events = fixture.server.state.hub.subscribe(&account);
    let before = persisted(pool).await;
    for _ in 0..3 {
        assert_eq!(
            read::<Schedule>(&fixture, &pc, "/v1/schedules/due-schedule").await,
            schedule
        );
        assert_eq!(
            read::<Reminder>(&fixture, &pc, "/v1/reminders/due-reminder").await,
            reminder
        );
    }
    assert_eq!(persisted(pool).await, before);
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
}
