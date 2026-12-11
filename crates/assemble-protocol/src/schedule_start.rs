//! 日程日期与真实时刻分开表达；纯日期的排序锚点不代表发生时刻，也不能用于提醒。

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::primitives::Timestamp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ScheduleStart {
    At(Timestamp),
    Date(NaiveDate),
}

impl ScheduleStart {
    pub const fn is_date_only(self) -> bool {
        matches!(self, Self::Date(_))
    }

    /// 沿用固定北京时间业务日历，只供索引、分页与重复日期推算。
    pub fn as_millis(self) -> i64 {
        match self {
            Self::At(at) => at.as_millis(),
            Self::Date(date) => {
                date.and_hms_opt(0, 0, 0)
                    .expect("valid calendar midnight")
                    .and_utc()
                    .timestamp_millis()
                    - 8 * 3_600_000
            }
        }
    }

    pub fn sort_at(self) -> Timestamp {
        Timestamp::from_millis(self.as_millis()).expect("supported schedule date")
    }

    pub fn from_storage(at: Timestamp, date_only: bool) -> Self {
        if date_only {
            let date = chrono::DateTime::from_timestamp_millis(at.as_millis() + 8 * 3_600_000)
                .expect("supported schedule date")
                .date_naive();
            Self::Date(date)
        } else {
            Self::At(at)
        }
    }

    pub fn in_range(self) -> bool {
        match self {
            Self::At(at) => (crate::schedule::EARLIEST_MILLIS..=crate::schedule::LATEST_MILLIS)
                .contains(&at.as_millis()),
            Self::Date(date) => (1990..=9999).contains(&date.year()),
        }
    }
}

impl From<Timestamp> for ScheduleStart {
    fn from(at: Timestamp) -> Self {
        Self::At(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip_without_a_fabricated_time() {
        let start: ScheduleStart = serde_json::from_str("\"2026-10-02\"").unwrap();
        assert!(start.is_date_only());
        assert_eq!(serde_json::to_string(&start).unwrap(), "\"2026-10-02\"");
        assert_eq!(ScheduleStart::from_storage(start.sort_at(), true), start);
        assert!(serde_json::from_str::<ScheduleStart>("\"2026-02-30\"").is_err());
        let at: ScheduleStart = serde_json::from_str("\"2026-10-02T13:00:00+08:00\"").unwrap();
        assert!(!at.is_date_only());
        assert_eq!(
            serde_json::to_string(&at).unwrap(),
            "\"2026-10-02T05:00:00.000Z\""
        );
    }
}
