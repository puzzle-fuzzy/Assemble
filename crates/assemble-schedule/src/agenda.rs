//! 时间窗查询的纯投影。只推算当前规则，不触发通知，也不推断每一场实际是否完成。

use std::iter::FusedIterator;

use assemble_protocol::agenda::{Kind, Query, QueryProblem, UnresolvedQuery};
use assemble_protocol::primitives::Timestamp;
use assemble_protocol::schedule::{
    EARLIEST_MILLIS, LATEST_MILLIS, LONGEST_EVENT_SECONDS, Reminder, ReminderStatus, Schedule,
};

use crate::occurrences::{Recurrence, exact_occurrence_at, exact_ordinal_range};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProjectionError {
    #[error("invalid agenda query: {0}")]
    InvalidQuery(#[from] QueryProblem),
    #[error("the schedule cannot be projected")]
    InvalidSchedule,
    #[error("the occurrence lies outside supported time bounds")]
    UnsupportedRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occurrence {
    pub at: Timestamp,
    pub end_at: Option<Timestamp>,
}

/// 只保存首末序号；调用方可正向或反向分页，并对实际迭代次数计预算。
/// 单系列受一年窗口和一年持续时间保护，不为全库预先分配场次数组。
#[derive(Debug, Clone)]
pub struct OccurrenceIter {
    rule: Recurrence,
    first: i64,
    last: i64,
    duration: Option<i64>,
}

impl OccurrenceIter {
    fn empty(rule: Recurrence) -> Self {
        Self {
            rule,
            first: 0,
            last: -1,
            duration: None,
        }
    }

    fn occurrence(&self, ordinal: i64) -> Occurrence {
        let at = exact_occurrence_at(&self.rule, ordinal);
        // 构造时已核查范围两端；其间单调场次和固定持续时间都在 Timestamp 范围内。
        Occurrence {
            at: Timestamp::from_millis(at).expect("validated occurrence time"),
            end_at: self.duration.map(|duration| {
                Timestamp::from_millis(at + duration).expect("validated occurrence end")
            }),
        }
    }
}

impl Iterator for OccurrenceIter {
    type Item = Occurrence;

    fn next(&mut self) -> Option<Self::Item> {
        if self.first > self.last {
            return None;
        }
        let ordinal = self.first;
        self.first += 1;
        Some(self.occurrence(ordinal))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let count =
            usize::try_from((self.last - self.first + 1).max(0)).expect("bounded occurrence count");
        (count, Some(count))
    }
}

impl DoubleEndedIterator for OccurrenceIter {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.first > self.last {
            return None;
        }
        let ordinal = self.last;
        self.last -= 1;
        Some(self.occurrence(ordinal))
    }
}

impl ExactSizeIterator for OccurrenceIter {}
impl FusedIterator for OccurrenceIter {}

/// 返回与 `[from, until)` 相交的真实场次起止时刻，不把开始时间裁成窗口起点。
pub fn project_schedule(
    schedule: &Schedule,
    query: &Query,
) -> Result<OccurrenceIter, ProjectionError> {
    query.validate()?;
    let content = &schedule.content;
    let rule = Recurrence::new(
        content.start_at.as_millis(),
        content.repeat,
        content.repeat_until.map(Timestamp::as_millis),
    );
    if query.kind == Kind::Reminder
        || query
            .schedule_status
            .is_some_and(|status| status != schedule.status)
    {
        return Ok(OccurrenceIter::empty(rule));
    }
    let start = content.start_at.as_millis();
    let until = content.repeat_until.map(Timestamp::as_millis);
    if !content.start_at.in_range()
        || until.is_some_and(|until| !(start..=LATEST_MILLIS).contains(&until))
    {
        return Err(ProjectionError::InvalidSchedule);
    }
    let duration = match content.end_at {
        Some(end) => {
            let duration = end.as_millis() - start;
            if !(1..=LONGEST_EVENT_SECONDS * 1000).contains(&duration)
                || end.as_millis() > LATEST_MILLIS
            {
                return Err(ProjectionError::InvalidSchedule);
            }
            Some(duration)
        }
        None if content.start_at.is_date_only() => Some(86_400_000),
        None => None,
    };
    // 有时长的场次只需 end>from：毫秒域中 start>=from-duration+1，点事件则 start>=from。
    let lower = query.from.as_millis() - duration.unwrap_or(0) + i64::from(duration.is_some());
    let upper = query.until.as_millis() - 1;
    let Some((first, last)) = exact_ordinal_range(&rule, lower, upper) else {
        return Ok(OccurrenceIter::empty(rule));
    };
    for ordinal in [first, last] {
        let at = exact_occurrence_at(&rule, ordinal);
        let end = at
            .checked_add(duration.unwrap_or(0))
            .ok_or(ProjectionError::UnsupportedRange)?;
        let earliest = EARLIEST_MILLIS
            - if content.start_at.is_date_only() {
                8 * 3_600_000
            } else {
                0
            };
        if !(earliest..=LATEST_MILLIS).contains(&at)
            || !(EARLIEST_MILLIS..=LATEST_MILLIS).contains(&end)
            || Timestamp::from_millis(at).is_none()
            || Timestamp::from_millis(end).is_none()
        {
            return Err(ProjectionError::UnsupportedRange);
        }
    }
    Ok(OccurrenceIter {
        rule,
        first,
        last,
        duration,
    })
}

pub fn reminder_matches(reminder: &Reminder, query: &Query) -> bool {
    query.kind != Kind::Schedule
        && query
            .reminder_status
            .is_none_or(|status| reminder.status == status)
        && reminder.content.due_at >= query.from
        && reminder.content.due_at < query.until
}

pub fn unresolved_matches(reminder: &Reminder, query: &UnresolvedQuery) -> bool {
    matches!(
        reminder.status,
        ReminderStatus::Scheduled | ReminderStatus::Fired
    ) && reminder.content.due_at <= query.through
}

#[cfg(test)]
mod tests {
    use super::*;
    use assemble_protocol::agenda::Kind;
    use assemble_protocol::schedule::{ReminderContent, Repeat, ScheduleContent, ScheduleStatus};
    use serde_json::json;

    fn at(text: &str) -> Timestamp {
        serde_json::from_value(json!(text)).unwrap()
    }

    fn schedule(start: &str, end: Option<&str>, repeat: Repeat) -> Schedule {
        let start = at(start);
        Schedule {
            participants: Vec::new(),
            id: "series".into(),
            version: 3,
            status: ScheduleStatus::Upcoming,
            created_by: "设备".into(),
            created_at: start,
            updated_at: start,
            content: ScheduleContent {
                title: "保存的系列".into(),
                start_at: start.into(),
                end_at: end.map(at),
                repeat,
                repeat_until: None,
                remind_before: None,
                location: None,
                notes: None,
            },
        }
    }

    fn query(from: &str, until: &str) -> Query {
        Query::new(at(from), at(until))
    }

    fn starts(schedule: &Schedule, query: &Query) -> Vec<Timestamp> {
        project_schedule(schedule, query)
            .unwrap()
            .map(|entry| entry.at)
            .collect()
    }

    #[test]
    fn half_open_windows_include_points_at_from_and_only_true_duration_overlaps() {
        let query = query("2026-11-30T00:00:00Z", "2026-12-01T00:00:00Z");
        let point = schedule("2026-11-30T00:00:00Z", None, Repeat::None);
        assert_eq!(starts(&point, &query), vec![query.from]);
        let at_end = schedule("2026-12-01T00:00:00Z", None, Repeat::None);
        assert!(starts(&at_end, &query).is_empty());
        let ending_at_start = schedule(
            "2026-11-29T23:00:00Z",
            Some("2026-11-30T00:00:00Z"),
            Repeat::None,
        );
        assert!(starts(&ending_at_start, &query).is_empty());
        let crossing = schedule(
            "2026-11-29T23:30:00Z",
            Some("2026-11-30T01:00:00Z"),
            Repeat::None,
        );
        let projected = project_schedule(&crossing, &query)
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(
            projected,
            vec![Occurrence {
                at: crossing.content.start_at.sort_at(),
                end_at: crossing.content.end_at
            }]
        );
        assert!(projected[0].at < query.from);
    }

    #[test]
    fn long_repeated_events_keep_every_intersecting_prior_occurrence() {
        let series = schedule(
            "2026-01-01T12:00:00Z",
            Some("2026-01-03T12:00:00Z"),
            Repeat::Daily,
        );
        let query = query("2026-01-03T00:00:00Z", "2026-01-04T00:00:00Z");
        assert_eq!(
            starts(&series, &query),
            vec![
                at("2026-01-01T12:00:00Z"),
                at("2026-01-02T12:00:00Z"),
                at("2026-01-03T12:00:00Z")
            ]
        );
    }

    #[test]
    fn an_entire_year_of_maximum_duration_events_is_lazy_and_not_page_clipped() {
        let series = schedule(
            "2024-01-01T00:00:00Z",
            Some("2025-01-01T00:00:00Z"),
            Repeat::Daily,
        );
        let query = query("2026-01-01T12:00:00Z", "2027-01-02T12:00:00Z");
        let mut occurrences = project_schedule(&series, &query).unwrap();
        assert_eq!(occurrences.len(), 732);
        assert_eq!(occurrences.next().unwrap().at, at("2025-01-01T00:00:00Z"));
        assert_eq!(
            occurrences.next_back().unwrap().at,
            at("2027-01-02T00:00:00Z")
        );
        assert_eq!(occurrences.len(), 730);
        assert_eq!(occurrences.by_ref().take(200).count(), 200);
        assert_eq!(occurrences.len(), 530);
        assert_eq!(occurrences.by_ref().count(), 530);
        assert_eq!(occurrences.next(), None);
        assert_eq!(occurrences.next_back(), None);
    }

    #[test]
    fn monthly_clamping_restores_the_original_day_and_handles_leap_years() {
        let ordinary = schedule("2023-01-31T01:00:00Z", None, Repeat::Monthly);
        let leap = schedule("2024-01-31T01:00:00Z", None, Repeat::Monthly);
        assert_eq!(
            starts(
                &ordinary,
                &query("2023-02-01T00:00:00Z", "2023-05-01T00:00:00Z")
            ),
            vec![
                at("2023-02-28T01:00:00Z"),
                at("2023-03-31T01:00:00Z"),
                at("2023-04-30T01:00:00Z")
            ]
        );
        assert_eq!(
            starts(
                &leap,
                &query("2024-02-01T00:00:00Z", "2024-05-01T00:00:00Z")
            ),
            vec![
                at("2024-02-29T01:00:00Z"),
                at("2024-03-31T01:00:00Z"),
                at("2024-04-30T01:00:00Z")
            ]
        );
        let leap_day = schedule("2024-02-29T01:00:00Z", None, Repeat::Monthly);
        assert_eq!(
            starts(
                &leap_day,
                &query("2025-02-01T00:00:00Z", "2025-04-01T00:00:00Z")
            ),
            vec![at("2025-02-28T01:00:00Z"), at("2025-03-29T01:00:00Z")]
        );
    }

    #[test]
    fn monthly_projection_keeps_the_existing_beijing_business_calendar() {
        // UTC 1 月 30 日傍晚是北京时间 1 月 31 日，不按 UTC 的 30 号重复。
        let series = schedule("2026-01-30T17:15:00Z", None, Repeat::Monthly);
        assert_eq!(
            starts(
                &series,
                &query("2026-02-01T00:00:00Z", "2026-04-01T00:00:00Z")
            ),
            vec![at("2026-02-27T17:15:00Z"), at("2026-03-30T17:15:00Z")]
        );
    }

    #[test]
    fn repeat_end_is_inclusive_while_query_until_remains_exclusive() {
        let mut series = schedule("2024-01-31T01:00:00Z", None, Repeat::Monthly);
        series.content.repeat_until = Some(at("2024-02-29T01:00:00Z"));
        assert_eq!(
            starts(
                &series,
                &query("2024-02-01T00:00:00Z", "2024-03-01T00:00:00Z")
            ),
            vec![at("2024-02-29T01:00:00Z")]
        );
        assert!(
            starts(
                &series,
                &query("2024-02-01T00:00:00Z", "2024-02-29T01:00:00Z")
            )
            .is_empty()
        );
        series.content.repeat_until = Some(at("2024-02-29T00:59:59.999Z"));
        assert!(
            starts(
                &series,
                &query("2024-02-01T00:00:00Z", "2024-03-01T00:00:00Z")
            )
            .is_empty()
        );
    }

    #[test]
    fn far_future_monthly_windows_do_not_inherit_the_legacy_thousand_year_clamp() {
        let series = schedule("1990-01-31T01:00:00Z", None, Repeat::Monthly);
        let query = Query::new(
            at("9999-01-01T00:00:00Z"),
            Timestamp::from_millis(LATEST_MILLIS + 1).unwrap(),
        );
        let expected = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
            .into_iter()
            .enumerate()
            .map(|(index, day)| at(&format!("9999-{:02}-{day:02}T01:00:00Z", index + 1)))
            .collect::<Vec<_>>();
        assert_eq!(starts(&series, &query), expected);
        assert_eq!(
            project_schedule(&series, &query)
                .unwrap()
                .rev()
                .map(|occurrence| occurrence.at)
                .collect::<Vec<_>>(),
            expected.into_iter().rev().collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_repeated_occurrence_crossing_the_business_time_ceiling_fails_without_clipping() {
        let series = schedule(
            "9998-01-01T00:00:00Z",
            Some("9998-01-02T00:00:00Z"),
            Repeat::Daily,
        );
        let query = Query::new(
            at("9999-12-31T00:00:00Z"),
            Timestamp::from_millis(LATEST_MILLIS + 1).unwrap(),
        );
        assert!(matches!(
            project_schedule(&series, &query),
            Err(ProjectionError::UnsupportedRange)
        ));
        let point = schedule("9999-12-31T23:59:59Z", None, Repeat::None);
        assert_eq!(
            starts(&point, &query),
            vec![Timestamp::from_millis(LATEST_MILLIS).unwrap()]
        );
    }

    #[test]
    fn kind_and_current_series_status_filters_do_not_invent_per_occurrence_completion() {
        let mut series = schedule("2026-01-01T00:00:00Z", None, Repeat::Daily);
        series.status = ScheduleStatus::Done;
        let mut query = query("2026-01-01T00:00:00Z", "2026-01-04T00:00:00Z");
        assert_eq!(starts(&series, &query).len(), 3);
        query.schedule_status = Some(ScheduleStatus::Upcoming);
        assert!(starts(&series, &query).is_empty());
        query.schedule_status = Some(ScheduleStatus::Done);
        assert_eq!(starts(&series, &query).len(), 3);
        query.schedule_status = None;
        query.kind = Kind::Reminder;
        assert!(starts(&series, &query).is_empty());
    }

    #[test]
    fn unusable_source_or_query_bounds_fail_explicitly_instead_of_returning_a_partial_series() {
        let mut series = schedule("2026-01-01T00:00:00Z", None, Repeat::Daily);
        let mut query = query("2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z");
        query.until = query.from;
        assert!(matches!(
            project_schedule(&series, &query),
            Err(ProjectionError::InvalidQuery(QueryProblem::InvalidWindow))
        ));
        query.until = at("2026-01-02T00:00:00Z");
        series.content.end_at = Some(series.content.start_at.sort_at());
        assert!(matches!(
            project_schedule(&series, &query),
            Err(ProjectionError::InvalidSchedule)
        ));
        series.content.end_at = Some(at("2027-01-03T00:00:00Z"));
        assert!(matches!(
            project_schedule(&series, &query),
            Err(ProjectionError::InvalidSchedule)
        ));
        series.content.end_at = None;
        series.content.repeat_until = Some(at("2025-01-01T00:00:00Z"));
        assert!(matches!(
            project_schedule(&series, &query),
            Err(ProjectionError::InvalidSchedule)
        ));
    }

    #[test]
    fn queries_agree_with_existing_recurrence_rules_without_using_their_window_shortcuts() {
        let windows = [
            query("2024-01-01T00:00:00Z", "2025-01-01T00:00:00Z"),
            query("2026-06-01T00:00:00Z", "2026-07-02T00:00:00Z"),
        ];
        for repeat in [Repeat::None, Repeat::Daily, Repeat::Weekly, Repeat::Monthly] {
            for duration in [None, Some(3 * 86_400_000), Some(366 * 86_400_000)] {
                let mut series = schedule("2020-01-30T17:15:00Z", None, repeat);
                series.content.end_at = duration.map(|duration| {
                    Timestamp::from_millis(series.content.start_at.as_millis() + duration).unwrap()
                });
                let rule = Recurrence::new(series.content.start_at.as_millis(), repeat, None);
                let existing = rule.upcoming(rule.start_at, 5000);
                for query in &windows {
                    let expected = existing
                        .iter()
                        .copied()
                        .filter(|at| {
                            *at < query.until.as_millis()
                                && duration.map_or_else(
                                    || *at >= query.from.as_millis(),
                                    |duration| *at + duration > query.from.as_millis(),
                                )
                        })
                        .map(|at| Timestamp::from_millis(at).unwrap())
                        .collect::<Vec<_>>();
                    assert_eq!(starts(&series, query), expected, "{repeat:?} {duration:?}");
                }
            }
        }
    }

    #[test]
    fn unhandled_reminders_include_scheduled_and_fired_through_the_fixed_cutoff_only() {
        let due = at("2026-01-02T00:00:00Z");
        let mut reminder = Reminder {
            id: "reminder".into(),
            version: 1,
            status: ReminderStatus::Scheduled,
            created_by: "设备".into(),
            created_at: due,
            updated_at: due,
            content: ReminderContent {
                title: "提醒".into(),
                due_at: due,
                notes: None,
            },
        };
        let window = query("2026-01-02T00:00:00Z", "2026-01-03T00:00:00Z");
        assert!(reminder_matches(&reminder, &window));
        assert!(!reminder_matches(
            &reminder,
            &query("2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z")
        ));
        let unresolved = UnresolvedQuery::new(due);
        assert!(unresolved_matches(&reminder, &unresolved));
        reminder.status = ReminderStatus::Fired;
        assert!(unresolved_matches(&reminder, &unresolved));
        reminder.content.due_at = Timestamp::from_millis(due.as_millis() + 1).unwrap();
        assert!(!unresolved_matches(&reminder, &unresolved));
        reminder.content.due_at = due;
        for status in [ReminderStatus::Dismissed, ReminderStatus::Cancelled] {
            reminder.status = status;
            assert!(!unresolved_matches(&reminder, &unresolved));
        }
    }
}
