//! 独立时间窗查询：只描述保存的当前规则，不把过去场次当作实际完成历史。

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::primitives::Timestamp;
use crate::schedule::{
    EARLIEST_MILLIS, LATEST_MILLIS, Location, Reminder, ReminderStatus, Repeat, Schedule,
    ScheduleStatus,
};

pub const DEFAULT_PAGE_SIZE: u16 = 100;
pub const MAX_PAGE_SIZE: u16 = 200;
/// 覆盖闰年的一年窗口；这是单次计算保护，不限制账户保存的记录数量。
pub const MAX_WINDOW_MILLIS: i64 = 366 * 86_400_000;
pub const MAX_CURSOR_BYTES: usize = 4096;

/// SQLite 非负 i64 修订号在线上用规范十进制字符串，避免 JavaScript 丢失精度。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Revision(i64);

impl Revision {
    pub const ZERO: Self = Self(0);

    pub const fn new(value: i64) -> Option<Self> {
        if value >= 0 { Some(Self(value)) } else { None }
    }

    pub const fn get(self) -> i64 {
        self.0
    }

    pub fn checked_next(self) -> Option<Self> {
        self.0.checked_add(1).and_then(Self::new)
    }
}

impl fmt::Display for Revision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Serialize for Revision {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Revision {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let value = text.parse::<i64>().ok().and_then(Self::new);
        value
            .filter(|value| value.to_string() == text)
            .ok_or_else(|| {
                serde::de::Error::custom("expected a canonical non-negative i64 decimal string")
            })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    All,
    Schedule,
    Reminder,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Asc,
    Desc,
}

const fn default_page_size() -> u16 {
    DEFAULT_PAGE_SIZE
}

/// 调用者按显示时区算好日界线后传入窗口；重复规则仍沿用既有北京时间月历。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Query {
    pub from: Timestamp,
    pub until: Timestamp,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_status: Option<ScheduleStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder_status: Option<ReminderStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_id: Option<String>,
    #[serde(default)]
    pub order: Order,
    #[serde(default = "default_page_size")]
    pub page_size: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

impl Query {
    pub fn new(from: Timestamp, until: Timestamp) -> Self {
        Self {
            from,
            until,
            kind: Kind::All,
            schedule_status: None,
            reminder_status: None,
            contact_id: None,
            order: Order::Asc,
            page_size: DEFAULT_PAGE_SIZE,
            cursor: None,
        }
    }

    pub fn validate(&self) -> Result<(), QueryProblem> {
        validate_window(self.from, self.until)?;
        validate_page(self.page_size, self.cursor.as_deref())?;
        if (self.kind == Kind::Schedule && self.reminder_status.is_some())
            || (self.kind == Kind::Reminder && self.schedule_status.is_some())
            || self.contact_id.as_deref().is_some_and(|id| {
                self.kind != Kind::Schedule || !crate::contacts::valid_contact_id(id)
            })
        {
            return Err(QueryProblem::InvalidFilter);
        }
        Ok(())
    }

    pub fn valid(&self) -> bool {
        self.validate().is_ok()
    }

    /// 回应与游标签名都使用这一份，不能把上一页游标递归装进新游标。
    #[must_use]
    pub fn normalized(&self) -> Self {
        Self {
            cursor: None,
            ..self.clone()
        }
    }
}

/// 到点且未处理另行分页；包括调度尚未推进到 fired 的 scheduled 提醒。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnresolvedQuery {
    pub through: Timestamp,
    #[serde(default)]
    pub order: Order,
    #[serde(default = "default_page_size")]
    pub page_size: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

impl UnresolvedQuery {
    pub fn new(through: Timestamp) -> Self {
        Self {
            through,
            order: Order::Asc,
            page_size: DEFAULT_PAGE_SIZE,
            cursor: None,
        }
    }

    pub fn validate(&self) -> Result<(), QueryProblem> {
        if !resource_time(self.through) {
            return Err(QueryProblem::InvalidWindow);
        }
        validate_page(self.page_size, self.cursor.as_deref())
    }

    pub fn valid(&self) -> bool {
        self.validate().is_ok()
    }

    #[must_use]
    pub fn normalized(&self) -> Self {
        Self {
            cursor: None,
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryProblem {
    InvalidWindow,
    WindowTooLarge,
    InvalidPageSize,
    InvalidFilter,
    InvalidCursor,
}

impl fmt::Display for QueryProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidWindow => "invalid agenda time window",
            Self::WindowTooLarge => "agenda time window exceeds 366 days",
            Self::InvalidPageSize => "agenda page size must be between 1 and 200",
            Self::InvalidFilter => "agenda status filter does not match the resource kind",
            Self::InvalidCursor => "invalid agenda cursor",
        })
    }
}

impl std::error::Error for QueryProblem {}

fn resource_time(time: Timestamp) -> bool {
    millisecond_time(time) && (EARLIEST_MILLIS..=LATEST_MILLIS).contains(&time.as_millis())
}

fn millisecond_time(time: Timestamp) -> bool {
    Timestamp::from_millis(time.as_millis()) == Some(time)
}

fn validate_window(from: Timestamp, until: Timestamp) -> Result<(), QueryProblem> {
    if !millisecond_time(from) || !millisecond_time(until) {
        return Err(QueryProblem::InvalidWindow);
    }
    let from = from.as_millis();
    let until = until.as_millis();
    // exclusive 上界多放一毫秒即可包含最后一个可保存时刻，不扩展到五位数年份。
    if from < EARLIEST_MILLIS - 8 * 3_600_000 || until > LATEST_MILLIS + 1 || from >= until {
        return Err(QueryProblem::InvalidWindow);
    }
    if until - from > MAX_WINDOW_MILLIS {
        return Err(QueryProblem::WindowTooLarge);
    }
    Ok(())
}

fn validate_page(page_size: u16, cursor: Option<&str>) -> Result<(), QueryProblem> {
    if !(1..=MAX_PAGE_SIZE).contains(&page_size) {
        return Err(QueryProblem::InvalidPageSize);
    }
    if cursor.is_some_and(|cursor| {
        cursor.is_empty()
            || cursor.len() > MAX_CURSOR_BYTES
            || !cursor
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    }) {
        return Err(QueryProblem::InvalidCursor);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleSummary {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub date_only: bool,
    pub id: String,
    pub version: i64,
    pub status: ScheduleStatus,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub participants: Vec<crate::contacts::Contact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    pub repeat: Repeat,
}

impl From<&Schedule> for ScheduleSummary {
    fn from(schedule: &Schedule) -> Self {
        Self {
            id: schedule.id.clone(),
            version: schedule.version,
            status: schedule.status,
            date_only: schedule.content.start_at.is_date_only(),
            title: schedule.content.title.clone(),
            participants: schedule.participants.clone(),
            location: schedule.content.location.clone(),
            repeat: schedule.content.repeat,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReminderSummary {
    pub id: String,
    pub version: i64,
    pub status: ReminderStatus,
    pub title: String,
    pub due_at: Timestamp,
}

impl From<&Reminder> for ReminderSummary {
    fn from(reminder: &Reminder) -> Self {
        Self {
            id: reminder.id.clone(),
            version: reminder.version,
            status: reminder.status,
            title: reminder.content.title.clone(),
            due_at: reminder.content.due_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Entry {
    Schedule {
        occurrence_at: Timestamp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occurrence_end_at: Option<Timestamp>,
        schedule: ScheduleSummary,
    },
    Reminder {
        reminder: ReminderSummary,
    },
}

impl Entry {
    pub fn sort_key(&self) -> SortKey {
        match self {
            Self::Schedule {
                occurrence_at,
                schedule,
                ..
            } => SortKey {
                at: *occurrence_at,
                kind: EntryKind::Schedule,
                id: schedule.id.clone(),
            },
            Self::Reminder { reminder } => SortKey {
                at: reminder.due_at,
                kind: EntryKind::Reminder,
                id: reminder.id.clone(),
            },
        }
    }
}

/// 同时刻先日程后提醒，再按 ASCII 资源标识区分；降序将整个键倒序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    Schedule,
    Reminder,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortKey {
    pub at: Timestamp,
    pub kind: EntryKind,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub query: Query,
    pub read_at: Timestamp,
    pub revision: Revision,
    pub entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnresolvedPage {
    pub query: UnresolvedQuery,
    pub read_at: Timestamp,
    pub revision: Revision,
    pub entries: Vec<ReminderSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::ScheduleContent;
    use serde_json::{Value, json};

    fn at(text: &str) -> Timestamp {
        serde_json::from_value(json!(text)).unwrap()
    }

    fn query() -> Query {
        Query::new(at("2026-01-01T00:00:00Z"), at("2026-01-02T00:00:00Z"))
    }

    #[test]
    fn contact_filters_are_schedule_only_and_preserved_in_cursor_bindings() {
        let mut filtered = query();
        assert!(
            serde_json::to_value(&filtered)
                .unwrap()
                .get("contactId")
                .is_none()
        );
        filtered.contact_id = Some("contact-one".into());
        assert_eq!(filtered.validate(), Err(QueryProblem::InvalidFilter));
        filtered.kind = Kind::Schedule;
        assert!(filtered.valid());
        assert_eq!(
            serde_json::to_value(&filtered).unwrap()["contactId"],
            "contact-one"
        );
        filtered.cursor = Some("opaque-cursor".into());
        let normalized = filtered.normalized();
        assert!(normalized.cursor.is_none());
        assert_eq!(normalized.contact_id.as_deref(), Some("contact-one"));
        filtered.contact_id = Some("contact-two".into());
        assert_ne!(normalized, filtered.normalized());
        filtered.kind = Kind::Reminder;
        assert_eq!(filtered.validate(), Err(QueryProblem::InvalidFilter));
        filtered.kind = Kind::Schedule;
        filtered.contact_id = Some(String::new());
        assert_eq!(filtered.validate(), Err(QueryProblem::InvalidFilter));
    }

    #[test]
    fn revisions_are_exact_canonical_non_negative_i64_strings() {
        for value in [0, 1, 9_007_199_254_740_993, i64::MAX] {
            let revision = Revision::new(value).unwrap();
            let wire = serde_json::to_value(revision).unwrap();
            assert_eq!(wire, json!(value.to_string()));
            assert_eq!(serde_json::from_value::<Revision>(wire).unwrap(), revision);
            assert_eq!(revision.get(), value);
        }
        for invalid in [
            "",
            "00",
            "01",
            "+1",
            "-0",
            "-1",
            "1.0",
            "1e2",
            " 1",
            "1 ",
            "1\n",
            "1\r\n",
            "9223372036854775808",
        ] {
            assert!(
                serde_json::from_value::<Revision>(json!(invalid)).is_err(),
                "{invalid:?}"
            );
        }
        for invalid in [json!(0), json!(true), Value::Null] {
            assert!(serde_json::from_value::<Revision>(invalid).is_err());
        }
        assert_eq!(Revision::default(), Revision::ZERO);
        assert_eq!(Revision::ZERO.checked_next(), Revision::new(1));
        assert!(Revision::new(-1).is_none());
        assert!(Revision::new(i64::MAX).unwrap().checked_next().is_none());
    }

    #[test]
    fn windows_are_half_open_positive_and_at_most_366_days() {
        let mut query = query();
        query.until = Timestamp::from_millis(query.from.as_millis() + MAX_WINDOW_MILLIS).unwrap();
        assert!(query.valid());
        query.until = Timestamp::from_millis(query.until.as_millis() + 1).unwrap();
        assert_eq!(query.validate(), Err(QueryProblem::WindowTooLarge));
        query.until = query.from;
        assert_eq!(query.validate(), Err(QueryProblem::InvalidWindow));
        query.until = Timestamp::from_millis(query.from.as_millis() - 1).unwrap();
        assert_eq!(query.validate(), Err(QueryProblem::InvalidWindow));
        let last = Query::new(
            Timestamp::from_millis(LATEST_MILLIS).unwrap(),
            Timestamp::from_millis(LATEST_MILLIS + 1).unwrap(),
        );
        assert!(last.valid());
        assert_eq!(
            serde_json::to_value(last.until).unwrap(),
            json!("9999-12-31T23:59:59.001Z")
        );
        assert!(
            !Query::new(
                last.from,
                Timestamp::from_millis(LATEST_MILLIS + 1000).unwrap()
            )
            .valid()
        );
        assert!(!Query::new(at("1989-12-31T15:59:59.999Z"), at("1990-01-01T01:00:00Z")).valid());
    }

    #[test]
    fn defaults_and_filter_and_page_guards_do_not_silently_clip() {
        let query: Query = serde_json::from_value(
            json!({"from":"2026-01-01T00:00:00Z","until":"2026-01-02T00:00:00Z"}),
        )
        .unwrap();
        assert_eq!(query.kind, Kind::All);
        assert_eq!(query.order, Order::Asc);
        assert_eq!(query.page_size, 100);
        for size in [0, 201, u16::MAX] {
            assert_eq!(
                Query {
                    page_size: size,
                    ..query.clone()
                }
                .validate(),
                Err(QueryProblem::InvalidPageSize)
            );
        }
        assert!(
            Query {
                page_size: 200,
                ..query.clone()
            }
            .valid()
        );
        assert_eq!(
            Query {
                kind: Kind::Schedule,
                reminder_status: Some(ReminderStatus::Fired),
                ..query.clone()
            }
            .validate(),
            Err(QueryProblem::InvalidFilter)
        );
        assert_eq!(
            Query {
                kind: Kind::Reminder,
                schedule_status: Some(ScheduleStatus::Done),
                ..query.clone()
            }
            .validate(),
            Err(QueryProblem::InvalidFilter)
        );
        for cursor in [
            String::new(),
            "x".repeat(MAX_CURSOR_BYTES + 1),
            "space here".into(),
            "行".into(),
        ] {
            assert_eq!(
                Query {
                    cursor: Some(cursor),
                    ..query.clone()
                }
                .validate(),
                Err(QueryProblem::InvalidCursor)
            );
        }
        assert!(
            Query {
                cursor: Some("eyJhIjoxfQ.signature-1_2".into()),
                ..query
            }
            .valid()
        );
    }

    #[test]
    fn sub_millisecond_bounds_are_rejected_and_equivalent_offsets_bind_identically() {
        let mut value = query();
        value.from = at("2026-01-01T00:00:00.0005Z");
        assert_eq!(value.validate(), Err(QueryProblem::InvalidWindow));
        value = query();
        value.until = at("2026-01-02T00:00:00.0009Z");
        assert_eq!(value.validate(), Err(QueryProblem::InvalidWindow));
        for sub_millisecond in ["2026-01-01T00:00:00.0005Z", "2026-01-01T00:00:00.0009Z"] {
            assert_eq!(
                UnresolvedQuery::new(at(sub_millisecond)).validate(),
                Err(QueryProblem::InvalidWindow)
            );
        }
        let mut offset: Query = serde_json::from_value(json!({"from":"2026-01-01T08:00:00+08:00","until":"2026-01-02T08:00:00+08:00","cursor":"old.page"})).unwrap();
        assert_eq!(offset.normalized(), query());
        offset.cursor = None;
        assert_eq!(
            serde_json::to_value(offset).unwrap(),
            serde_json::to_value(query()).unwrap()
        );
        let unresolved = UnresolvedQuery {
            cursor: Some("old.page".into()),
            ..UnresolvedQuery::new(query().until)
        };
        assert_eq!(unresolved.normalized(), UnresolvedQuery::new(query().until));
    }

    #[test]
    fn page_entries_are_summaries_and_occurrence_keys_do_not_collapse_a_series() {
        let source = Schedule {
            participants: Vec::new(),
            id: "series".into(),
            version: 9,
            status: ScheduleStatus::Done,
            created_by: "设备".into(),
            created_at: query().from,
            updated_at: query().until,
            content: ScheduleContent {
                title: "月末安排".into(),
                start_at: at("2026-01-31T01:00:00Z").into(),
                end_at: None,
                repeat: Repeat::Monthly,
                repeat_until: None,
                remind_before: Some(30),
                notes: Some("private note must stay in detail".into()),
                location: Some(Location {
                    label: "车站".into(),
                    address: "真实导航地址".into(),
                }),
            },
        };
        let first = Entry::Schedule {
            occurrence_at: at("2026-02-28T01:00:00Z"),
            occurrence_end_at: None,
            schedule: ScheduleSummary::from(&source),
        };
        let second = Entry::Schedule {
            occurrence_at: at("2026-03-31T01:00:00Z"),
            occurrence_end_at: None,
            schedule: ScheduleSummary::from(&source),
        };
        assert_ne!(first.sort_key(), second.sort_key());
        let wire = serde_json::to_value(&first).unwrap();
        assert_eq!(wire["kind"], "schedule");
        assert_eq!(wire["occurrenceAt"], "2026-02-28T01:00:00.000Z");
        assert_eq!(wire["schedule"]["status"], "done");
        assert_eq!(wire["schedule"]["location"]["address"], "真实导航地址");
        assert!(wire["schedule"].get("notes").is_none());
        assert!(wire["schedule"].get("startAt").is_none());
        let page = Page {
            query: query(),
            read_at: query().until,
            revision: Revision::new(9_007_199_254_740_993).unwrap(),
            entries: vec![first, second],
            next_cursor: Some("next.page".into()),
        };
        let mut wire = serde_json::to_value(&page).unwrap();
        assert_eq!(serde_json::from_value::<Page>(wire.clone()).unwrap(), page);
        assert!(!wire.to_string().contains("private note"));
        wire.as_object_mut().unwrap().remove("revision");
        assert!(serde_json::from_value::<Page>(wire).is_err());
    }

    #[test]
    fn ordering_uses_the_entire_stable_tuple_including_kind_and_id() {
        let at = query().from;
        let mut keys = [
            SortKey {
                at,
                kind: EntryKind::Reminder,
                id: "a".into(),
            },
            SortKey {
                at,
                kind: EntryKind::Schedule,
                id: "b".into(),
            },
            SortKey {
                at,
                kind: EntryKind::Schedule,
                id: "a".into(),
            },
        ];
        keys.sort();
        assert_eq!(
            keys.iter()
                .map(|key| (key.kind, key.id.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (EntryKind::Schedule, "a"),
                (EntryKind::Schedule, "b"),
                (EntryKind::Reminder, "a")
            ]
        );
        keys.reverse();
        assert_eq!(keys[0].kind, EntryKind::Reminder);
    }
}
