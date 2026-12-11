//! 按标识读取不依赖近期工作名单；冲突必须重新读取完整记录，再交给助手判断。

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use assemble_client::{Client, RequestOptions};
use assemble_mcp::planning::Now;
use assemble_mcp::session::SignedIn;
use assemble_mcp::tools::{
    self, Call, Failure, ReminderChanges, ScheduleChanges, WantedReminderStatus,
    WantedScheduleStatus,
};
use assemble_protocol::account::Account;
use assemble_protocol::device::Device;
use assemble_protocol::origin::ServerOrigin;
use assemble_protocol::primitives::{Platform, Timestamp};
use assemble_protocol::schedule::{
    Location, Reminder, ReminderContent, ReminderStatus, Repeat, Schedule, ScheduleContent,
    ScheduleStatus,
};
use assemble_store::secret::SecretString;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use support::*;

const SYNTHETIC_BEARER: &str = "q1-race-synthetic-bearer-not-for-output";

struct World {
    fixture: Fixture,
    signed: SignedIn,
    cancel: CancellationToken,
}

impl World {
    async fn new() -> Self {
        let fixture = fixture().await;
        let device = register(
            &fixture.server,
            &browser(&fixture.server),
            'p',
            ASSISTANT,
            common::USERNAME,
        )
        .await;
        let me = device.me(&device.options()).await.unwrap();
        Self {
            fixture,
            signed: SignedIn {
                client: device.client,
                account: me.account,
                device: me.device,
            },
            cancel: device.cancel,
        }
    }

    fn call(&self) -> Call<'_> {
        Call {
            signed_in: &self.signed,
            cancel: &self.cancel,
            now: Now::at(chrono::Local::now()),
        }
    }

    fn options(&self) -> RequestOptions<'_> {
        options(&self.cancel)
    }

    async fn schedule(&self, at: Timestamp) -> Schedule {
        self.signed
            .client
            .create_schedule(&schedule_content(at), None, &self.options())
            .await
            .unwrap()
    }

    async fn reminder(&self, at: Timestamp) -> Reminder {
        self.signed
            .client
            .create_reminder(&reminder_content(at), None, &self.options())
            .await
            .unwrap()
    }
}

fn after_days(days: i64) -> Timestamp {
    Timestamp::from_millis(Timestamp::now().as_millis() + days * 86_400_000).unwrap()
}

fn schedule_content(at: Timestamp) -> ScheduleContent {
    ScheduleContent {
        title: "远处的完整日程".into(),
        start_at: at.into(),
        end_at: Timestamp::from_millis(at.as_millis() + 3_600_000),
        repeat: Repeat::None,
        repeat_until: None,
        remind_before: Some(30),
        location: Some(Location {
            label: "上海虹桥站".into(),
            address: "上海市闵行区申虹路 1500 号".into(),
        }),
        notes: Some("私人第一行\n私人第二行".into()),
    }
}

fn reminder_content(at: Timestamp) -> ReminderContent {
    ReminderContent {
        title: "远处的完整提醒".into(),
        due_at: at,
        notes: Some("提醒的私人备注\n保留原文".into()),
    }
}

#[tokio::test]
async fn historical_closed_records_are_complete_and_reads_do_not_change_notifications_or_state() {
    let world = World::new().await;
    let old = after_days(-30);
    let pool = &world.fixture.server.state.pool;
    let mut schedules = Vec::new();
    let mut reminders = Vec::new();
    for (status, wire) in [
        (ScheduleStatus::Done, "done"),
        (ScheduleStatus::Cancelled, "cancelled"),
    ] {
        let mut saved = world.schedule(old).await;
        sqlx::query("UPDATE schedules SET status=?, version=7, updated_at=? WHERE id=?")
            .bind(wire)
            .bind(old.as_millis())
            .bind(&saved.id)
            .execute(pool)
            .await
            .unwrap();
        saved.status = status;
        saved.version = 7;
        saved.updated_at = old;
        schedules.push(saved);
    }
    for (status, wire) in [
        (ReminderStatus::Dismissed, "dismissed"),
        (ReminderStatus::Cancelled, "cancelled"),
    ] {
        let mut saved = world.reminder(old).await;
        sqlx::query("UPDATE reminders SET status=?, version=9, updated_at=? WHERE id=?")
            .bind(wire)
            .bind(old.as_millis())
            .bind(&saved.id)
            .execute(pool)
            .await
            .unwrap();
        saved.status = status;
        saved.version = 9;
        saved.updated_at = old;
        reminders.push(saved);
    }
    sqlx::query("INSERT INTO notifications (id,account_id,kind,title,schedule_id,raised_at) VALUES ('q1-unread',?,'schedule','尚未读的通知',?,?)")
        .bind(&world.signed.account.id)
        .bind(&schedules[0].id)
        .bind(Timestamp::now().as_millis())
        .execute(pool)
        .await
        .unwrap();
    let before: Vec<(String, Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT id,read_at,invalidated_at FROM notifications ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    let listing = world.signed.client.planner(&world.options()).await.unwrap();
    assert_eq!(listing.schedules, Vec::new());
    assert_eq!(listing.reminders, Vec::new());
    for saved in &schedules {
        for _ in 0..2 {
            let text = tools::schedule_get(&world.call(), &saved.id).await.unwrap();
            let actual: Schedule = serde_json::from_str(&text).unwrap();
            assert_eq!(&actual, saved);
        }
    }
    for saved in &reminders {
        for _ in 0..2 {
            let text = tools::reminder_get(&world.call(), &saved.id).await.unwrap();
            let actual: Reminder = serde_json::from_str(&text).unwrap();
            assert_eq!(&actual, saved);
        }
    }
    let after: Vec<(String, Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT id,read_at,invalidated_at FROM notifications ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(after, before);
}

async fn fill_earlier_working_list(world: &World, schedule: &str, reminder: &str) {
    let earlier = after_days(1).as_millis();
    let pool = &world.fixture.server.state.pool;
    // 只准备一次性测试库：500 条更早的安排把目标挤出工作名单，不改变产品的名单规则。
    sqlx::query("WITH RECURSIVE series(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM series WHERE i<499) INSERT INTO schedules (id,account_id,title,start_at,repeat,status,version,created_by,created_at,updated_at) SELECT 'q1-filler-s-'||i,account_id,'其他日程',?,'none','upcoming',1,created_by,created_at,updated_at FROM schedules CROSS JOIN series WHERE id=?")
        .bind(earlier)
        .bind(schedule)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("WITH RECURSIVE series(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM series WHERE i<499) INSERT INTO reminders (id,account_id,title,due_at,status,version,created_by,created_at,updated_at) SELECT 'q1-filler-r-'||i,account_id,'其他提醒',?,'scheduled',1,created_by,created_at,updated_at FROM reminders CROSS JOIN series WHERE id=?")
        .bind(earlier)
        .bind(reminder)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_501st_records_outside_the_seven_day_summary_can_be_read_updated_and_deleted() {
    let world = World::new().await;
    let schedule = world.schedule(after_days(60)).await;
    let reminder = world.reminder(after_days(60)).await;
    fill_earlier_working_list(&world, &schedule.id, &reminder.id).await;
    let listing = world.signed.client.planner(&world.options()).await.unwrap();
    assert_eq!(listing.schedules.len(), 500);
    assert_eq!(listing.reminders.len(), 500);
    assert!(!listing.schedules.iter().any(|item| item.id == schedule.id));
    assert!(!listing.reminders.iter().any(|item| item.id == reminder.id));
    let summary = tools::planner(&world.call(), &tools::PlannerInput::default())
        .await
        .unwrap();
    assert!(!summary.contains(&schedule.id));
    assert!(!summary.contains(&reminder.id));
    let full: Schedule = serde_json::from_str(
        &tools::schedule_get(&world.call(), &schedule.id)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(full, schedule);
    let full: Reminder = serde_json::from_str(
        &tools::reminder_get(&world.call(), &reminder.id)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(full, reminder);
    tools::update_schedule(
        &world.call(),
        &schedule.id,
        1,
        &ScheduleChanges {
            title: Some("改过的远处日程".into()),
            ..ScheduleChanges::default()
        },
    )
    .await
    .unwrap();
    tools::update_reminder(
        &world.call(),
        &reminder.id,
        1,
        &ReminderChanges {
            title: Some("改过的远处提醒".into()),
            ..ReminderChanges::default()
        },
    )
    .await
    .unwrap();
    let moved = world
        .signed
        .client
        .schedule(&schedule.id, &world.options())
        .await
        .unwrap();
    assert_eq!(moved.version, 2);
    assert_eq!(moved.content.title, "改过的远处日程");
    assert_eq!(moved.content.location, schedule.content.location);
    assert_eq!(moved.content.notes, schedule.content.notes);
    let moved = world
        .signed
        .client
        .reminder(&reminder.id, &world.options())
        .await
        .unwrap();
    assert_eq!(moved.version, 2);
    assert_eq!(moved.content.title, "改过的远处提醒");
    assert_eq!(moved.content.due_at, reminder.content.due_at);
    assert_eq!(moved.content.notes, reminder.content.notes);
    tools::delete_schedule(&world.call(), &schedule.id, 2)
        .await
        .unwrap();
    tools::delete_reminder(&world.call(), &reminder.id, 2)
        .await
        .unwrap();
    assert_eq!(
        tools::schedule_get(&world.call(), &schedule.id)
            .await
            .unwrap_err(),
        Failure::NotFound
    );
    assert_eq!(
        tools::reminder_get(&world.call(), &reminder.id)
            .await
            .unwrap_err(),
        Failure::NotFound
    );
}

#[tokio::test]
async fn unknown_foreign_and_deleted_ids_have_the_same_not_found_result() {
    let world = World::new().await;
    create_account(&world.fixture.server, "other", "另一位用户").await;
    let other = register(
        &world.fixture.server,
        &browser(&world.fixture.server),
        'q',
        "另一台设备",
        "other",
    )
    .await;
    let foreign_schedule = other
        .client
        .create_schedule(&schedule_content(after_days(1)), None, &other.options())
        .await
        .unwrap();
    let foreign_reminder = other
        .client
        .create_reminder(&reminder_content(after_days(1)), None, &other.options())
        .await
        .unwrap();
    let deleted_schedule = world.schedule(after_days(1)).await;
    let deleted_reminder = world.reminder(after_days(1)).await;
    world
        .signed
        .client
        .delete_schedule(&deleted_schedule.id, 1, &world.options())
        .await
        .unwrap();
    world
        .signed
        .client
        .delete_reminder(&deleted_reminder.id, 1, &world.options())
        .await
        .unwrap();
    for id in [
        "missing-resource",
        &foreign_schedule.id,
        &deleted_schedule.id,
    ] {
        assert_eq!(
            tools::schedule_get(&world.call(), id).await.unwrap_err(),
            Failure::NotFound
        );
    }
    for id in [
        "missing-resource",
        &foreign_reminder.id,
        &deleted_reminder.id,
    ] {
        assert_eq!(
            tools::reminder_get(&world.call(), id).await.unwrap_err(),
            Failure::NotFound
        );
    }
}

#[derive(Clone, Copy)]
enum Resource {
    Schedule,
    Reminder,
}

impl Resource {
    fn record(self, version: i64) -> Value {
        let mut resource = json!({
            "id":"item", "version":version, "createdBy":"其他设备",
            "createdAt":"2026-11-01T01:00:00.000Z", "updatedAt":"2026-11-30T02:00:00.000Z",
            "title":if version == 1 { "旧标题" } else { "别处最新标题" },
            "notes":if version == 1 { "旧备注" } else { "新的完整备注\n第二行" }
        });
        match self {
            Self::Schedule => {
                resource["status"] = json!(if version == 1 {
                    "upcoming"
                } else {
                    "cancelled"
                });
                resource["startAt"] = json!("2026-12-31T03:00:00.000Z");
                resource["endAt"] = json!("2026-12-31T04:00:00.000Z");
                resource["repeat"] = json!("weekly");
                resource["repeatUntil"] = json!("2027-01-31T03:00:00.000Z");
                resource["remindBefore"] = json!(30);
                resource["location"] = json!({"label":"车站", "address":"导航地址与地点标题不同"});
            }
            Self::Reminder => {
                resource["status"] = json!(if version == 1 {
                    "scheduled"
                } else {
                    "dismissed"
                });
                resource["dueAt"] = json!("2026-12-31T03:00:00.000Z");
            }
        }
        resource
    }
}

#[derive(Clone)]
struct Race {
    resource: Resource,
    reads: Arc<AtomicUsize>,
    writes: Arc<AtomicUsize>,
    planner_reads: Arc<AtomicUsize>,
    after_write: Option<StatusCode>,
}

async fn race_read(State(state): State<Race>) -> (StatusCode, Json<Value>) {
    state.reads.fetch_add(1, Ordering::SeqCst);
    if state.writes.load(Ordering::SeqCst) > 0 {
        if let Some(status) = state.after_write {
            let code = if status == StatusCode::NOT_FOUND {
                "NOT_FOUND"
            } else {
                "UNAUTHORIZED"
            };
            return (
                status,
                Json(json!({"error":{"code":code,"message":"resource unavailable"}})),
            );
        }
        return (StatusCode::OK, Json(state.resource.record(3)));
    }
    (StatusCode::OK, Json(state.resource.record(1)))
}

async fn race_write(
    State(state): State<Race>,
    Json(input): Json<Value>,
) -> (StatusCode, Json<Value>) {
    assert_eq!(input["version"], 1);
    state.writes.fetch_add(1, Ordering::SeqCst);
    (
        StatusCode::CONFLICT,
        Json(json!({"error":{"code":"VERSION_CONFLICT","message":"changed elsewhere"}})),
    )
}

async fn race_planner(State(state): State<Race>) -> Json<Value> {
    state.planner_reads.fetch_add(1, Ordering::SeqCst);
    Json(json!({"revision":"0","schedules":[],"reminders":[],"notifications":[],"navigation":[]}))
}

async fn racing_server(
    resource: Resource,
    after_write: Option<StatusCode>,
) -> (SignedIn, Race, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        ServerOrigin::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let state = Race {
        resource,
        reads: Arc::default(),
        writes: Arc::default(),
        planner_reads: Arc::default(),
        after_write,
    };
    let router = Router::new()
        .route("/v1/planner", get(race_planner))
        .route(
            "/v1/{resource}/{id}",
            get(race_read).put(race_write).delete(race_write),
        )
        .route("/v1/{resource}/{id}/{action}", post(race_write))
        .with_state(state.clone());
    let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let now = Timestamp::now();
    let client = Client::new(origin).unwrap();
    client.set_bearer(Some(SecretString::new(SYNTHETIC_BEARER)));
    let signed = SignedIn {
        client,
        account: Account {
            id: "account".into(),
            username: "alex".into(),
            display_name: "Alex".into(),
            email: None,
            avatar_url: None,
            created_at: now,
        },
        device: Device {
            id: "device".into(),
            name: "助手".into(),
            platform: Platform::Macos,
            online: false,
            last_seen_at: None,
            created_at: now,
        },
    };
    (signed, state, http)
}

#[tokio::test]
async fn conflict_reloads_the_full_current_resource_once_without_retrying_any_write() {
    for resource in [Resource::Schedule, Resource::Reminder] {
        for operation in 0..3 {
            let (signed, state, http) = racing_server(resource, None).await;
            let cancel = CancellationToken::new();
            let call = Call {
                signed_in: &signed,
                cancel: &cancel,
                now: Now::at(chrono::Local::now()),
            };
            let result = match (resource, operation) {
                (Resource::Schedule, 0) => {
                    tools::update_schedule(
                        &call,
                        "item",
                        1,
                        &ScheduleChanges {
                            title: Some("想改成的标题".into()),
                            ..ScheduleChanges::default()
                        },
                    )
                    .await
                }
                (Resource::Schedule, 1) => {
                    tools::set_schedule_status(&call, "item", 1, WantedScheduleStatus::Done).await
                }
                (Resource::Schedule, _) => tools::delete_schedule(&call, "item", 1).await,
                (Resource::Reminder, 0) => {
                    tools::update_reminder(
                        &call,
                        "item",
                        1,
                        &ReminderChanges {
                            title: Some("想改成的标题".into()),
                            ..ReminderChanges::default()
                        },
                    )
                    .await
                }
                (Resource::Reminder, 1) => {
                    tools::set_reminder_status(&call, "item", 1, WantedReminderStatus::Dismissed)
                        .await
                }
                (Resource::Reminder, _) => tools::delete_reminder(&call, "item", 1).await,
            };
            let Failure::ChangedElsewhere(current) = result.unwrap_err() else {
                panic!("expected a conflict")
            };
            assert!(!current.contains(SYNTHETIC_BEARER));
            let current: Value = serde_json::from_str(&current).unwrap();
            assert_eq!(current, resource.record(3));
            assert_eq!(state.writes.load(Ordering::SeqCst), 1);
            assert_eq!(
                state.reads.load(Ordering::SeqCst),
                if operation == 1 { 1 } else { 2 }
            );
            assert_eq!(
                state.planner_reads.load(Ordering::SeqCst),
                usize::from(matches!(resource, Resource::Schedule) && operation == 0)
            );
            http.abort();
        }
    }
}

#[tokio::test]
async fn a_conflict_reload_respects_deleted_or_no_longer_authorized_resources() {
    for resource in [Resource::Schedule, Resource::Reminder] {
        for (status, expected) in [
            (StatusCode::NOT_FOUND, Failure::NotFound),
            (StatusCode::UNAUTHORIZED, Failure::LoggedOut),
        ] {
            let (signed, state, http) = racing_server(resource, Some(status)).await;
            let cancel = CancellationToken::new();
            let call = Call {
                signed_in: &signed,
                cancel: &cancel,
                now: Now::at(chrono::Local::now()),
            };
            let result = match resource {
                Resource::Schedule => {
                    tools::set_schedule_status(&call, "item", 1, WantedScheduleStatus::Done).await
                }
                Resource::Reminder => {
                    tools::set_reminder_status(&call, "item", 1, WantedReminderStatus::Dismissed)
                        .await
                }
            };
            assert!(
                !result
                    .as_ref()
                    .unwrap_err()
                    .message()
                    .contains(SYNTHETIC_BEARER)
            );
            assert_eq!(result.unwrap_err(), expected);
            assert_eq!(state.writes.load(Ordering::SeqCst), 1);
            assert_eq!(state.reads.load(Ordering::SeqCst), 1);
            assert_eq!(state.planner_reads.load(Ordering::SeqCst), 0);
            http.abort();
        }
    }
}
