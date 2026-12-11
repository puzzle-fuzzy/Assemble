//! 日程规划：日程、提醒，以及它们到点之后生成的通知。
//!
//! - **改动带着版本号。** 修改、改状态、删除都要带上看到时的那个版本；对不上就拒绝，
//!   并给一个稳定的错误码。两台设备各改各的，不会悄悄互相覆盖。
//! - **新建可以带稳定键。** 相同键与首次归一化内容才可重放；改内容、换操作或旧键缺少
//!   原始指纹会明确冲突。原记录已删除时不复活，省略键则每次新建。
//! - **任何一处改动，整份名单推给这个账户的所有设备。** 不做增量合并：
//!   日程、提醒、未读通知加起来很小，整份推过去，各端直接替换。
//! - **通知落在数据库里，不只是推一把。** 事件流可能断；设备重新连上时拉一次名单，
//!   就能把断线期间到的通知补上。同一场只通知一次靠的是通知的编号：
//!   日程的通知编号由"日程 + 场次时刻"决定，数据库不会让同一个编号出现两行。
//!
//! 到点检查见 [`tick`]：每一场只通知一次，太晚的不补，提醒不管多晚都补。

pub mod agenda;
pub mod archive;
pub mod contacts;
pub mod locations;
pub mod notifications;
pub mod reminders;
pub mod schedules;
pub mod tick;

use std::future::Future;
use std::sync::Arc;

use assemble_protocol::error::codes;
use assemble_protocol::events::Event;
use assemble_protocol::primitives::Timestamp;
use assemble_protocol::schedule::Planner;
use axum::Json;
use axum::extract::State;
use axum::http::header::HeaderMap;
use sha2::{Digest, Sha256};
use sqlx::SqliteExecutor;

use crate::auth::Identity;
use crate::error::ApiError;
use crate::events::{Hub, Message};
use crate::http::Shared;

/// 名单里"最近"的边界：七天。
///
/// 名单不是"这个账户的全部记录"，是"还用得上的那一些"：还可能再提醒的，加上最近七天里
/// 动过的（刚完成、刚取消、刚到点还没人处理的，以及没读的通知）。这样它才不会随着时间
/// 只增不减——到了条数的上限，按时间排在前面的旧记录会先把新的挤出去。
/// 刚标完成、刚取消的那一条不会当场消失：接口上按标识还取得到，日程也还能改回进行中。
/// 桌面端的界面目前只摆还在进行中的，不给撤回的入口（所以那里的取消要先确认）。
pub const RECENT_MILLIS: i64 = 7 * 24 * 60 * 60 * 1000;

/// 每一类名单最多返回多少条。
pub const LISTING_LIMIT: i64 = 500;

/// 未读的通知最多返回多少条。
pub const NOTIFICATION_LIMIT: i64 = 100;

/// `GET /v1/planner`：这个账户的日程、提醒与还没读的通知。
pub async fn planner(
    State(state): State<Shared>,
    identity: Identity,
    headers: HeaderMap,
) -> Result<Json<Planner>, ApiError> {
    let mut planner = planner_of(&state.pool, &identity.account_id, Timestamp::now()).await?;
    if headers
        .get("x-assemble-date-only-schedules")
        .and_then(|value| value.to_str().ok())
        != Some("1")
    {
        hide_date_only(&mut planner);
    }
    Ok(Json(planner))
}

/// 组一份名单。推送事件与接口回答用的是同一个函数，两边看到的永远一致。
pub async fn planner_of(
    pool: &sqlx::SqlitePool,
    account_id: &str,
    now: Timestamp,
) -> Result<Planner, sqlx::Error> {
    planner_of_after(pool, account_id, now, std::future::ready(())).await
}

async fn planner_of_after(
    pool: &sqlx::SqlitePool,
    account_id: &str,
    now: Timestamp,
    after_revision: impl Future<Output = ()>,
) -> Result<Planner, sqlx::Error> {
    let mut tx = pool.begin().await?;
    // 第一条读语句固定本页视图；修订号、三份名单与导航不能来自不同次提交。
    let revision = agenda::revision(&mut tx, account_id).await?;
    after_revision.await;
    let since = now.as_millis() - RECENT_MILLIS;
    // 还可能再提醒的日程：一次性的，是最近七天里开始的；重复的，还没有停下来
    // （或者刚停不到七天）。早就过去的一次性日程状态一直停在"进行中"，却再也不会提醒。
    let schedules: Vec<schedules::ScheduleRow> = sqlx::query_as(
        "SELECT * FROM schedules \
         WHERE account_id = ? AND ( \
           (status = 'upcoming' AND (start_at >= ? \
             OR (repeat != 'none' AND (repeat_until IS NULL OR repeat_until >= ?)))) \
           OR (status != 'upcoming' AND updated_at >= ?)) \
         ORDER BY start_at, rowid LIMIT ?",
    )
    .bind(account_id)
    .bind(since)
    .bind(since)
    .bind(since)
    .bind(LISTING_LIMIT)
    .fetch_all(&mut *tx)
    .await?;
    // 到点之后一直没人处理的提醒，和它的通知一样只留七天；还没到点的一直留着。
    let reminders: Vec<reminders::ReminderRow> = sqlx::query_as(
        "SELECT * FROM reminders \
         WHERE account_id = ? \
         AND (status = 'scheduled' OR (status = 'fired' AND due_at >= ?) OR updated_at >= ?) \
         ORDER BY due_at, rowid LIMIT ?",
    )
    .bind(account_id)
    .bind(since)
    .bind(since)
    .bind(LISTING_LIMIT)
    .fetch_all(&mut *tx)
    .await?;
    let notifications: Vec<notifications::NotificationRow> = sqlx::query_as(
        "SELECT * FROM notifications \
         WHERE account_id = ? AND read_at IS NULL AND invalidated_at IS NULL AND raised_at >= ? \
         ORDER BY raised_at DESC, rowid DESC LIMIT ?",
    )
    .bind(account_id)
    .bind(since)
    .bind(NOTIFICATION_LIMIT)
    .fetch_all(&mut *tx)
    .await?;
    let navigation = locations::listing(&mut *tx, account_id).await?;
    let mut schedules: Vec<_> = schedules.iter().map(schedules::ScheduleRow::view).collect();
    contacts::fill_schedules(&mut tx, account_id, &mut schedules).await?;
    tx.commit().await?;
    Ok(Planner {
        revision,
        navigation,
        schedules,
        reminders: reminders.iter().map(reminders::ReminderRow::view).collect(),
        notifications: notifications
            .iter()
            .map(notifications::NotificationRow::view)
            .collect(),
    })
}

/// 一处改动之后，把整份名单推给这个账户的所有设备。
pub async fn publish(hub: &Hub, pool: &sqlx::SqlitePool, account_id: &str) {
    publish_at(hub, pool, account_id, Timestamp::now()).await;
}

/// 名单按 `now` 这一刻算。调度那一轮把它自己的时刻传进来：推出去的名单和这一轮生成的通知
/// 对应同一刻，测试里用固定的时间也不依赖真实时钟。2026-12-02 夹具里写死的日期满了七天，
/// 用真实时钟算的名单里不再有那一轮刚生成的通知。
pub async fn publish_at(hub: &Hub, pool: &sqlx::SqlitePool, account_id: &str, now: Timestamp) {
    let mut planner = match planner_of(pool, account_id, now).await {
        Ok(planner) => planner,
        Err(error) => {
            // 改动已经落盘，只是没能推出去：设备下次对账时会拉到。记下来，不让调用方失败。
            tracing::error!(%error, "the planner could not be listed for an event");
            return;
        }
    };
    // 旧客户端不能解码纯日期；新版桌面只把事件当失效信号，再经带能力头的 HTTP 读取。
    hide_date_only(&mut planner);
    hub.publish(
        account_id,
        Message::Event {
            audience: None,
            event: Arc::new(Event::PlannerChanged { planner }),
        },
    );
}

fn hide_date_only(planner: &mut Planner) {
    let hidden: std::collections::HashSet<_> = planner
        .schedules
        .iter()
        .filter(|schedule| schedule.content.start_at.is_date_only())
        .map(|schedule| schedule.id.clone())
        .collect();
    planner
        .schedules
        .retain(|schedule| !hidden.contains(&schedule.id));
    planner
        .navigation
        .retain(|binding| binding.resource != "schedule" || !hidden.contains(&binding.id));
}

/// 枚举在线上的拼法。
pub fn spelling<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// 从线上的拼法读回枚举。库里存了不认识的值时返回 `None`，由调用方决定怎么收场。
pub fn parse<T: serde::de::DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(text.to_owned())).ok()
}

/// 库里的毫秒数换回时间点。
pub fn time(millis: i64) -> Timestamp {
    Timestamp::from_millis(millis).unwrap_or_else(Timestamp::now)
}

/// `Idempotency-Key` 请求头：可以不带；带了就得是 1 到 128 个字母、数字、点、下划线或横线。
pub fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(value) = headers.get("idempotency-key") else {
        return Ok(None);
    };
    let text = value
        .to_str()
        .map_err(|_| ApiError::invalid("the Idempotency-Key header is not valid text"))?;
    if is_mutation_key(text) {
        Ok(Some(text.to_owned()))
    } else {
        Err(ApiError::invalid(
            "the Idempotency-Key header must be 1 to 128 characters of letters, digits, '.', '_' or '-'",
        ))
    }
}

fn is_mutation_key(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// 只摘要已经清理并按实际落库毫秒归一的内容，不把原文写进回执或日志。
pub fn request_fingerprint(content: &impl serde::Serialize) -> Result<String, ApiError> {
    let bytes = serde_json::to_vec(&(1, content))
        .map_err(|_| ApiError::internal("planner request fingerprint unavailable"))?;
    Ok(assemble_protocol::primitives::to_hex(&Sha256::digest(
        bytes,
    )))
}

/// 一个键属于整个账户，不能换成另一种创建操作，也不能悄悄换内容。
pub async fn mutated<'e, E>(
    executor: E,
    account_id: &str,
    key: &str,
    resource: &str,
    fingerprint: &str,
) -> Result<Option<String>, ApiError>
where
    E: SqliteExecutor<'e, Database = sqlx::Sqlite>,
{
    let prior: Option<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT resource, resource_id, fingerprint FROM planner_mutations WHERE account_id = ? AND key = ?",
    )
    .bind(account_id)
    .bind(key)
    .fetch_optional(executor)
    .await?;
    let Some((kind, id, recorded)) = prior else {
        return Ok(None);
    };
    if kind != resource {
        return Err(ApiError::conflict(
            "PLANNER_REQUEST_CONFLICT",
            "the request key belongs to another operation",
        ));
    }
    let Some(recorded) = recorded else {
        return Err(ApiError::conflict(
            "PLANNER_REQUEST_LEGACY",
            "the original request content was not recorded; inspect the existing resource before starting a new action",
        ));
    };
    if recorded != fingerprint {
        return Err(ApiError::conflict(
            "PLANNER_REQUEST_CONFLICT",
            "the request key was used for different content",
        ));
    }
    Ok(Some(id))
}

/// 写锁拿到之后再核验；等锁期间撤销的设备不能继续写入或重放。
pub async fn revalidate_write(
    executor: impl SqliteExecutor<'_, Database = sqlx::Sqlite>,
    identity: &Identity,
) -> Result<(), ApiError> {
    let allowed: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.account_id WHERE d.id=? AND d.account_id=? AND a.suspended_at IS NULL)")
        .bind(&identity.device_id).bind(&identity.account_id).fetch_one(executor).await?;
    if allowed {
        Ok(())
    } else {
        Err(ApiError::unauthorized())
    }
}

/// 记下一个用过的键。
pub async fn remember(
    executor: impl SqliteExecutor<'_, Database = sqlx::Sqlite>,
    account_id: &str,
    key: &str,
    resource: &str,
    resource_id: &str,
    fingerprint: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO planner_mutations (account_id, key, resource, resource_id, fingerprint) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(account_id)
    .bind(key)
    .bind(resource)
    .bind(resource_id)
    .bind(fingerprint)
    .execute(executor)
    .await?;
    Ok(())
}

pub fn version_conflict() -> ApiError {
    ApiError::conflict(
        codes::VERSION_CONFLICT,
        "the record was changed elsewhere; fetch it again",
    )
}

pub fn invalid_state(message: impl Into<String>) -> ApiError {
    ApiError::conflict(codes::INVALID_STATE, message)
}

pub fn not_acceptable(what: &str) -> ApiError {
    ApiError::invalid(format!("the {what} is not acceptable"))
}
