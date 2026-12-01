//! 私人文字采集、外部整理作业和经授权的提案采纳；服务端不执行模型。
use std::collections::BTreeSet;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::primitives::{Timestamp, is_text, is_valid_id};
use crate::schedule::{ReminderContent, ScheduleContent};

pub const TEXT_MAX: usize = 100_000;
pub const LEASE_MILLIS: i64 = 5 * 60 * 1000;
pub const MAX_ATTEMPTS: u32 = 3;
pub const TIMEZONE: &str = "Asia/Shanghai";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureCreate {
    pub request_id: String,
    pub text: String,
    pub recorded_at: Timestamp,
    #[serde(default)]
    pub occurred_at: Option<Timestamp>,
    pub timezone: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureUpdate {
    pub version: i64,
    pub text: String,
    #[serde(default)]
    pub occurred_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capture {
    pub id: String,
    pub version: i64,
    pub sequence: i64,
    /// 墓碑为空串；删除不会在整理快照中继续保留正文。
    pub text: String,
    pub recorded_at: Timestamp,
    pub occurred_at: Option<Timestamp>,
    pub timezone: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub deleted_at: Option<Timestamp>,
}

const fn page_size() -> u16 {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureQuery {
    #[serde(default)]
    pub after: i64,
    pub through: Option<i64>,
    #[serde(default = "page_size")]
    pub page_size: u16,
}

impl Default for CaptureQuery {
    fn default() -> Self {
        Self {
            after: 0,
            through: None,
            page_size: page_size(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturePage {
    pub items: Vec<Capture>,
    pub through: i64,
    pub next_after: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Invalidated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub id: String,
    pub version: i64,
    pub slot_date: String,
    pub manual: bool,
    pub due_at: Timestamp,
    pub status: ReviewStatus,
    pub attempt: u32,
    pub input_through: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewList {
    pub items: Vec<Review>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewLease {
    pub fence: i64,
    pub expires_at: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewClaimInput {
    pub request_id: String,
    #[serde(default)]
    pub manual: bool,
    #[serde(default)]
    pub slot_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimedReview {
    pub review: Review,
    pub lease: ReviewLease,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewClaim {
    pub claim: Option<ClaimedReview>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseInput {
    pub fence: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewInputQuery {
    pub fence: i64,
    #[serde(default)]
    pub after: i64,
    #[serde(default = "page_size")]
    pub page_size: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewInput {
    pub position: i64,
    pub capture: Capture,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewInputs {
    pub items: Vec<ReviewInput>,
    pub through: i64,
    pub next_after: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskStatus {
    Open,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskContent {
    pub title: String,
    pub notes: Option<String>,
    pub planned_date: Option<String>,
    pub due_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub version: i64,
    pub status: TaskStatus,
    #[serde(flatten)]
    pub content: TaskContent,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreate {
    pub request_id: String,
    #[serde(flatten)]
    pub content: TaskContent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskUpdate {
    pub version: i64,
    pub status: TaskStatus,
    #[serde(flatten)]
    pub content: TaskContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskList {
    pub items: Vec<Task>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "content", rename_all = "camelCase")]
pub enum LifeAction {
    Task(TaskContent),
    Reminder(ReminderContent),
    Schedule(ScheduleContent),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub action_id: String,
    pub source_ids: Vec<String>,
    pub action: LifeAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub text: String,
    pub source_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewResult {
    pub facts: Vec<Finding>,
    pub suggestions: Vec<Suggestion>,
    pub questions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSubmit {
    pub request_id: String,
    pub fence: i64,
    pub result: ReviewResult,
}

/// 用户选定的是原文的具体版本；回顾不会改动该原件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewSourceVersion {
    pub id: String,
    pub version: i64,
}

/// 为一日补写的回顾，只收已经核实的事实和待确认问题。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewSaveSelected {
    pub request_id: String,
    pub slot_date: String,
    pub sources: Vec<ReviewSourceVersion>,
    pub result: ReviewResult,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewFailureCode {
    ExternalUnavailable,
    InvalidResult,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFail {
    pub fence: i64,
    pub error_code: ReviewFailureCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProposalStatus {
    Pending,
    Applied,
    Dismissed,
    Invalidated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    pub id: String,
    pub review_id: String,
    pub action_id: String,
    pub version: i64,
    pub status: ProposalStatus,
    pub action: LifeAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDetail {
    pub review: Review,
    pub result: Option<ReviewResult>,
    pub proposals: Vec<Proposal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalApply {
    pub request_id: String,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalApplied {
    pub proposal: Proposal,
    pub resource_kind: String,
    pub resource_id: String,
}

pub fn valid_text(text: &str) -> bool {
    is_text(text, TEXT_MAX)
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

pub fn valid_request_id(value: &str) -> bool {
    value.len() <= 128 && is_valid_id(value)
}

pub fn valid_task(content: &TaskContent) -> bool {
    is_text(&content.title, 200)
        && !content.title.chars().any(char::is_control)
        && content.notes.as_ref().is_none_or(|text| {
            text.encode_utf16().count() <= TEXT_MAX
                && !text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        })
        && content
            .planned_date
            .as_ref()
            .is_none_or(|date| valid_date(date))
}

pub fn valid_date(value: &str) -> bool {
    value.len() == 10
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 4 | 7) {
                byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        })
        && NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok()
}

pub fn valid_result(result: &ReviewResult) -> bool {
    let total = result
        .facts
        .iter()
        .map(|value| {
            value.text.encode_utf16().count()
                + value.source_ids.iter().map(String::len).sum::<usize>()
        })
        .sum::<usize>()
        + result
            .questions
            .iter()
            .map(|value| value.encode_utf16().count())
            .sum::<usize>()
        + result
            .suggestions
            .iter()
            .map(|value| {
                value.action_id.len()
                    + value.source_ids.iter().map(String::len).sum::<usize>()
                    + match &value.action {
                        LifeAction::Task(content) => {
                            content.title.encode_utf16().count()
                                + content
                                    .notes
                                    .as_ref()
                                    .map_or(0, |text| text.encode_utf16().count())
                        }
                        LifeAction::Reminder(content) => {
                            content.title.encode_utf16().count()
                                + content
                                    .notes
                                    .as_ref()
                                    .map_or(0, |text| text.encode_utf16().count())
                        }
                        LifeAction::Schedule(content) => {
                            content.title.encode_utf16().count()
                                + content
                                    .notes
                                    .as_ref()
                                    .map_or(0, |text| text.encode_utf16().count())
                                + content.location.as_ref().map_or(0, |location| {
                                    location.label.len() + location.address.len()
                                })
                        }
                    }
            })
            .sum::<usize>();
    total <= 24_000
        && result.facts.len() <= 64
        && result.questions.len() <= 32
        && result.suggestions.len() <= 64
        && result
            .facts
            .iter()
            .all(|finding| valid_text(&finding.text) && valid_sources(&finding.source_ids))
        && result.questions.iter().all(|text| valid_text(text))
        && result.suggestions.iter().enumerate().all(|(index, value)| {
            valid_request_id(&value.action_id)
                && valid_sources(&value.source_ids)
                && !result.suggestions[..index]
                    .iter()
                    .any(|prior| prior.action_id == value.action_id)
                && match &value.action {
                    LifeAction::Task(content) => valid_task(content),
                    LifeAction::Reminder(content) => content.cleaned().is_some(),
                    LifeAction::Schedule(content) => content.cleaned().is_some(),
                }
        })
}

pub fn valid_selected_review(input: &ReviewSaveSelected) -> bool {
    if !valid_request_id(&input.request_id)
        || !valid_date(&input.slot_date)
        || !(1..=100).contains(&input.sources.len())
        || input.result.facts.is_empty()
        || !input.result.suggestions.is_empty()
        || !valid_result(&input.result)
    {
        return false;
    }
    let mut selected = BTreeSet::new();
    input.sources.iter().all(|source| {
        is_valid_id(&source.id) && source.version > 0 && selected.insert(source.id.as_str())
    }) && input
        .result
        .facts
        .iter()
        .flat_map(|fact| &fact.source_ids)
        .all(|id| selected.contains(id.as_str()))
}

fn valid_sources(sources: &[String]) -> bool {
    !sources.is_empty()
        && sources.len() <= 32
        && sources
            .iter()
            .enumerate()
            .all(|(index, id)| is_valid_id(id) && !sources[..index].contains(id))
}

/// 最近一个北京时间十八点槽；UTC 存储，不依赖服务器本地时区。
pub fn daily_slot(now: Timestamp) -> (String, Timestamp) {
    const DAY: i64 = 86_400_000;
    const OFFSET: i64 = 8 * 3_600_000;
    const HOUR_18: i64 = 18 * 3_600_000;
    let local = now.as_millis() + OFFSET;
    let day = (local - HOUR_18).div_euclid(DAY);
    let due = day * DAY + HOUR_18 - OFFSET;
    let date = DateTime::<Utc>::from_timestamp_millis(day * DAY)
        .map_or_else(String::new, |date| date.format("%Y-%m-%d").to_string());
    (date, Timestamp::from_millis(due).unwrap_or(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time(text: &str) -> Timestamp {
        Timestamp::from_millis(
            DateTime::parse_from_rfc3339(text)
                .unwrap()
                .timestamp_millis(),
        )
        .unwrap()
    }

    #[test]
    fn daily_slot_uses_the_beijing_eighteen_boundary_and_utc_storage() {
        assert_eq!(
            daily_slot(time("2026-12-02T09:59:59.999Z")),
            ("2026-12-01".into(), time("2026-12-01T10:00:00.000Z"))
        );
        assert_eq!(
            daily_slot(time("2026-12-02T10:00:00.000Z")),
            ("2026-12-02".into(), time("2026-12-02T10:00:00.000Z"))
        );
        assert_eq!(CaptureQuery::default().page_size, 100);
    }

    #[test]
    fn planned_day_is_validated_without_inventing_a_midnight_due_time() {
        let mut task = TaskContent {
            title: "整理资料".into(),
            notes: None,
            planned_date: Some("2028-02-29".into()),
            due_at: None,
        };
        assert!(valid_task(&task));
        assert!(task.due_at.is_none());
        task.planned_date = Some("2027-02-29".into());
        assert!(!valid_task(&task));
        assert!(!valid_date("2027-2-01"));
        assert!(!valid_date("-001-01-01"));
    }

    #[test]
    fn result_budget_counts_all_findings_and_requires_unambiguous_sources() {
        let mut value = ReviewResult {
            facts: vec![Finding {
                text: "a".repeat(20_000),
                source_ids: vec!["capture".into()],
            }],
            questions: vec!["b".repeat(10_000)],
            suggestions: vec![],
        };
        assert!(!valid_result(&value));
        value.questions.clear();
        assert!(valid_result(&value));
        value.facts[0].source_ids.clear();
        assert!(!valid_result(&value));
    }

    #[test]
    fn selected_review_limits_facts_to_explicit_versioned_sources() {
        let mut input = ReviewSaveSelected {
            request_id: "review-nov-28".into(),
            slot_date: "2026-11-28".into(),
            sources: vec![ReviewSourceVersion {
                id: "capture-a".into(),
                version: 2,
            }],
            result: ReviewResult {
                facts: vec![Finding {
                    text: "晚上去了商场".into(),
                    source_ids: vec!["capture-a".into()],
                }],
                suggestions: vec![],
                questions: vec![],
            },
        };
        assert!(valid_selected_review(&input));
        input.sources.push(input.sources[0].clone());
        assert!(!valid_selected_review(&input));
        input.sources.pop();
        input.sources[0].version = 0;
        assert!(!valid_selected_review(&input));
        input.sources[0].version = 2;
        input.result.facts[0].source_ids[0] = "capture-b".into();
        assert!(!valid_selected_review(&input));
    }
}
