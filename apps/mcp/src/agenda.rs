//! 完整日程窗口与未处理提醒：保留真实分页、修订号和读取边界。

use assemble_client::ClientError;
use assemble_protocol::{
    agenda,
    schedule::{ReminderStatus, ScheduleStatus},
};
use rmcp::schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    planning,
    tools::{Call, Failure, explain},
};

#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    #[default]
    All,
    Schedule,
    Reminder,
}
#[derive(Debug, Clone, Copy, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Order {
    #[default]
    Asc,
    Desc,
}
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleFilter {
    Upcoming,
    Done,
    Cancelled,
}
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReminderFilter {
    Scheduled,
    Fired,
    Dismissed,
    Cancelled,
}

fn page_size() -> u16 {
    100
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Query {
    /// 含起点，必须有 UTC 偏移；最大窗口 366 天。
    pub from: String,
    /// 不含终点，必须有 UTC 偏移。
    pub until: String,
    #[serde(default)]
    pub kind: Kind,
    /// 本人联系人标签 id；有此筛选时省略 kind 或 all 均查询日程，不接受 reminder。
    pub contact_id: Option<String>,
    pub schedule_status: Option<ScheduleFilter>,
    pub reminder_status: Option<ReminderFilter>,
    #[serde(default)]
    pub order: Order,
    #[serde(default = "page_size")]
    pub page_size: u16,
    /// 后续页原样使用 nextCursor，同时保持其他条件不变。
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Unhandled {
    /// 包含此时刻的所有尚未处理提醒；翻页时固定此边界。
    pub through: String,
    #[serde(default)]
    pub order: Order,
    #[serde(default = "page_size")]
    pub page_size: u16,
    pub cursor: Option<String>,
}

impl Order {
    const fn protocol(self) -> agenda::Order {
        match self {
            Self::Asc => agenda::Order::Asc,
            Self::Desc => agenda::Order::Desc,
        }
    }
}

impl Query {
    fn protocol(&self) -> Result<agenda::Query, Failure> {
        let mut value = agenda::Query::new(time(&self.from)?, time(&self.until)?);
        value.kind = match self.kind {
            Kind::All if self.contact_id.is_some() => agenda::Kind::Schedule,
            Kind::All => agenda::Kind::All,
            Kind::Schedule => agenda::Kind::Schedule,
            Kind::Reminder => agenda::Kind::Reminder,
        };
        if self.contact_id.is_some() && matches!(self.kind, Kind::Reminder) {
            return Err(Failure::Rejected(
                "contactId 只能筛选日程参与人，不能与 kind=reminder 一起查询。".into(),
            ));
        }
        value.contact_id.clone_from(&self.contact_id);
        value.schedule_status = self.schedule_status.map(|status| match status {
            ScheduleFilter::Upcoming => ScheduleStatus::Upcoming,
            ScheduleFilter::Done => ScheduleStatus::Done,
            ScheduleFilter::Cancelled => ScheduleStatus::Cancelled,
        });
        value.reminder_status = self.reminder_status.map(|status| match status {
            ReminderFilter::Scheduled => ReminderStatus::Scheduled,
            ReminderFilter::Fired => ReminderStatus::Fired,
            ReminderFilter::Dismissed => ReminderStatus::Dismissed,
            ReminderFilter::Cancelled => ReminderStatus::Cancelled,
        });
        value.order = self.order.protocol();
        value.page_size = self.page_size;
        value.cursor.clone_from(&self.cursor);
        if !value.valid() {
            return Err(Failure::Rejected("查询条件无效：时间窗须在 366 天内，pageSize 为 1 至 200，筛选与类型一致，并保留原分页游标。".into()));
        }
        Ok(value)
    }
}
fn time(value: &str) -> Result<assemble_protocol::primitives::Timestamp, Failure> {
    // 查询边界不能被口语适配静默截掉亚毫秒精度或归一化闰秒。
    if chrono::DateTime::parse_from_rfc3339(value.trim()).is_ok_and(|time| {
        time.timestamp_subsec_nanos() >= 1_000_000_000
            || time.timestamp_subsec_nanos() % 1_000_000 != 0
    }) {
        return Err(Failure::Rejected(
            "查询时间须能精确表示为整毫秒，且不使用闰秒，请明确调整边界。".into(),
        ));
    }
    planning::parse_time(value).map_err(|problem| Failure::Rejected(problem.message("查询时间")))
}
fn failure(error: &ClientError) -> Failure {
    match error {
        ClientError::Http { remote_code, .. } if remote_code.as_deref() == Some("QUERY_STALE") => {
            Failure::Rejected(
                "查询期间资料已变化；丢弃本批分页并从第一页重新查询，不能把已有页当作完整结果。"
                    .into(),
            )
        }
        ClientError::Http { remote_code, .. }
            if remote_code.as_deref() == Some("INVALID_CURSOR") =>
        {
            Failure::Rejected("分页游标无效或服务已重启；保持时间边界并从第一页重新查询。".into())
        }
        ClientError::Http { remote_code, .. }
            if remote_code.as_deref() == Some("QUERY_TOO_COMPLEX") =>
        {
            Failure::Rejected(
                "查询展开超过安全上限；缩短时间窗后重查，当前结果不能证明没有安排或冲突。".into(),
            )
        }
        _ => explain(error),
    }
}
fn encode(value: &impl serde::Serialize) -> Result<String, Failure> {
    serde_json::to_string(value).map_err(|_| Failure::Other("查询结果无法编码。".into()))
}

pub async fn query(call: &Call<'_>, input: &Query) -> Result<String, Failure> {
    let result = call
        .client()
        .planner_agenda(&input.protocol()?, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&result)
}
pub async fn unhandled(call: &Call<'_>, input: &Unhandled) -> Result<String, Failure> {
    let mut query = agenda::UnresolvedQuery::new(time(&input.through)?);
    query.order = input.order.protocol();
    query.page_size = input.page_size;
    query.cursor.clone_from(&input.cursor);
    if !query.valid() {
        return Err(Failure::Rejected(
            "查询条件无效：pageSize 为 1 至 200，并使用服务端返回的原游标。".into(),
        ));
    }
    let result = call
        .client()
        .unhandled_reminders(&query, &call.options())
        .await
        .map_err(|error| failure(&error))?;
    encode(&result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offset_bounds_and_real_query_validation_are_preserved() {
        let parse = |from, until, page_size| {
            serde_json::from_value::<Query>(
                serde_json::json!({"from":from,"until":until,"pageSize":page_size}),
            )
            .unwrap()
        };
        let query = parse(
            "2026-12-01T00:00:00+08:00",
            "2026-12-02T00:00:00+08:00",
            200,
        )
        .protocol()
        .unwrap();
        assert_eq!(
            query.from.as_millis(),
            time("2026-11-30T16:00:00Z").unwrap().as_millis()
        );
        assert!(
            parse("2026-12-01T00:00:00", "2026-12-02T00:00:00Z", 100)
                .protocol()
                .is_err()
        );
        assert!(
            parse("2026-12-01T00:00:00Z", "2026-12-01T00:00:00Z", 100)
                .protocol()
                .is_err()
        );
        assert!(
            parse("2026-12-01T00:00:00Z", "2026-12-02T00:00:00Z", 201)
                .protocol()
                .is_err()
        );
        assert!(
            parse("2026-12-01T00:00:00.0001Z", "2026-12-02T00:00:00Z", 100)
                .protocol()
                .is_err()
        );
        assert!(
            parse("2016-12-31T23:59:60Z", "2017-01-02T00:00:00Z", 100)
                .protocol()
                .is_err()
        );
    }
    #[test]
    fn pagination_failures_require_restart_or_narrowing() {
        for code in ["QUERY_STALE", "INVALID_CURSOR", "QUERY_TOO_COMPLEX"] {
            assert!(matches!(
                failure(&ClientError::Http {
                    status: 409,
                    remote_code: Some(code.into())
                }),
                Failure::Rejected(_)
            ));
        }
    }

    #[test]
    fn contact_filters_select_schedules_without_changing_legacy_unfiltered_queries() {
        let base = serde_json::json!({
            "from":"2026-12-01T00:00:00+08:00",
            "until":"2027-01-01T00:00:00+08:00"
        });
        let parse = |value| serde_json::from_value::<Query>(value).unwrap().protocol();
        assert_eq!(parse(base.clone()).unwrap().kind, agenda::Kind::All);
        let mut filtered = base;
        filtered["contactId"] = serde_json::json!("contact-example");
        for kind in [None, Some("all"), Some("schedule")] {
            let mut input = filtered.clone();
            if let Some(kind) = kind {
                input["kind"] = serde_json::json!(kind);
            }
            let query = parse(input).unwrap();
            assert_eq!(query.kind, agenda::Kind::Schedule);
            assert_eq!(query.contact_id.as_deref(), Some("contact-example"));
        }
        filtered["kind"] = serde_json::json!("reminder");
        assert!(parse(filtered.clone()).is_err());
        filtered["kind"] = serde_json::json!("schedule");
        filtered["contactId"] = serde_json::json!("");
        assert!(parse(filtered).is_err());
    }
}
