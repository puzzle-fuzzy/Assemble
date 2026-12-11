//! 独立时间窗与到点未处理查询；不推进调度，不读取或修改通知。

mod cursor;

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::future::Future;

use assemble_protocol::agenda::{
    Entry, EntryKind, Kind, Order, Page, Query, QueryProblem, ReminderSummary, Revision,
    ScheduleSummary, SortKey, UnresolvedPage, UnresolvedQuery,
};
use assemble_protocol::error::codes;
use assemble_protocol::primitives::Timestamp;
use assemble_schedule::agenda::{ProjectionError, project_schedule, reminder_matches};
use axum::Json;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query as HttpQuery, State};
use axum::http::StatusCode;
use futures_util::TryStreamExt;
use sqlx::{QueryBuilder, Sqlite, SqliteConnection, SqlitePool};

use super::reminders::ReminderRow;
use super::schedules::ScheduleRow;
use crate::auth::Identity;
use crate::error::ApiError;
use crate::http::Shared;
use cursor::BoundQuery;

pub use cursor::CursorKey;

const CANDIDATE_LIMIT: i64 = 10_000;
const EVALUATION_LIMIT: u64 = 100_000;

pub(super) async fn revision(
    connection: &mut SqliteConnection,
    account: &str,
) -> Result<Revision, sqlx::Error> {
    let value: i64 = sqlx::query_scalar("SELECT planner_revision FROM accounts WHERE id=?")
        .bind(account)
        .fetch_one(connection)
        .await?;
    Revision::new(value).ok_or_else(|| {
        sqlx::Error::Decode(Box::new(std::io::Error::other("invalid planner revision")))
    })
}

pub async fn query(
    State(state): State<Shared>,
    identity: Identity,
    input: Result<HttpQuery<Query>, QueryRejection>,
) -> Result<Json<Page>, ApiError> {
    let HttpQuery(input) = input.map_err(|_| ApiError::invalid("invalid agenda query"))?;
    Ok(Json(
        window_page(
            &state.pool,
            &identity.account_id,
            input,
            &state.agenda_cursor_key,
            std::future::ready(()),
        )
        .await?,
    ))
}

pub async fn unhandled(
    State(state): State<Shared>,
    identity: Identity,
    input: Result<HttpQuery<UnresolvedQuery>, QueryRejection>,
) -> Result<Json<UnresolvedPage>, ApiError> {
    let HttpQuery(input) =
        input.map_err(|_| ApiError::invalid("invalid unhandled-reminder query"))?;
    input.validate().map_err(invalid_query)?;
    state.agenda_cursor_key.ready()?;
    let mut tx = state.pool.begin().await?;
    let revision = revision(&mut tx, &identity.account_id).await?;
    let read_at = Timestamp::now();
    let binding = BoundQuery::Unhandled(input.normalized());
    let after = input
        .cursor
        .as_deref()
        .map(|cursor| {
            state
                .agenda_cursor_key
                .decode(cursor, &identity.account_id, &binding, revision)
        })
        .transpose()?;
    if after
        .as_ref()
        .is_some_and(|key| key.kind != EntryKind::Reminder)
    {
        return Err(cursor::invalid());
    }
    let mut sql = QueryBuilder::<Sqlite>::new("SELECT * FROM reminders WHERE account_id=");
    sql.push_bind(&identity.account_id)
        .push(" AND status IN ('scheduled','fired') AND due_at<=")
        .push_bind(input.through.as_millis());
    if let Some(after) = &after {
        sql.push(match input.order {
            Order::Asc => " AND (due_at,id) > (",
            Order::Desc => " AND (due_at,id) < (",
        })
        .push_bind(after.at.as_millis())
        .push(",")
        .push_bind(&after.id)
        .push(")");
    }
    sql.push(match input.order {
        Order::Asc => " ORDER BY due_at ASC,id ASC LIMIT ",
        Order::Desc => " ORDER BY due_at DESC,id DESC LIMIT ",
    })
    .push_bind(i64::from(input.page_size) + 1);
    let rows: Vec<ReminderRow> = sql.build_query_as().fetch_all(&mut *tx).await?;
    tx.commit().await?;
    let mut entries: Vec<ReminderSummary> = rows
        .into_iter()
        .map(|row| ReminderSummary::from(&row.view()))
        .collect();
    let more = entries.len() > usize::from(input.page_size);
    entries.truncate(usize::from(input.page_size));
    let next_cursor = if more {
        entries
            .last()
            .map(|last| {
                state.agenda_cursor_key.encode(
                    &identity.account_id,
                    binding,
                    revision,
                    SortKey {
                        at: last.due_at,
                        kind: EntryKind::Reminder,
                        id: last.id.clone(),
                    },
                )
            })
            .transpose()?
    } else {
        None
    };
    Ok(Json(UnresolvedPage {
        query: input.normalized(),
        read_at,
        revision,
        entries,
        next_cursor,
    }))
}

async fn window_page(
    pool: &SqlitePool,
    account: &str,
    input: Query,
    key: &CursorKey,
    after_revision: impl Future<Output = ()>,
) -> Result<Page, ApiError> {
    input.validate().map_err(invalid_query)?;
    key.ready()?;
    let mut tx = pool.begin().await?;
    let revision = revision(&mut tx, account).await?;
    let read_at = Timestamp::now();
    after_revision.await;
    if let Some(contact_id) = &input.contact_id {
        super::contacts::require_contact(&mut tx, account, contact_id).await?;
    }
    let binding = BoundQuery::Window(input.normalized());
    let after = input
        .cursor
        .as_deref()
        .map(|cursor| key.decode(cursor, account, &binding, revision))
        .transpose()?;
    let mut selection = Selection::new(&input, after);
    let mut budget = Budget::default();
    if input.kind != Kind::Reminder {
        let status = input.schedule_status.map(|value| super::spelling(&value));
        // 分开时点、长区间和重复候选，让 SQLite 使用各自的范围索引；精确相交由共用规则判断。
        for sql in [
            "SELECT * FROM schedules WHERE account_id=? AND repeat='none' AND date_only=1 AND start_at+86400000>? AND start_at<? AND (? IS NULL OR status=?) AND (? IS NULL OR EXISTS(SELECT 1 FROM schedule_participants sp WHERE sp.account_id=schedules.account_id AND sp.schedule_id=schedules.id AND sp.contact_id=?)) LIMIT ?",
            "SELECT * FROM schedules WHERE account_id=? AND repeat='none' AND date_only=0 AND end_at IS NULL AND start_at>=? AND start_at<? AND (? IS NULL OR status=?) AND (? IS NULL OR EXISTS(SELECT 1 FROM schedule_participants sp WHERE sp.account_id=schedules.account_id AND sp.schedule_id=schedules.id AND sp.contact_id=?)) LIMIT ?",
            "SELECT * FROM schedules WHERE account_id=? AND repeat='none' AND date_only=0 AND end_at IS NOT NULL AND end_at>? AND start_at<? AND (? IS NULL OR status=?) AND (? IS NULL OR EXISTS(SELECT 1 FROM schedule_participants sp WHERE sp.account_id=schedules.account_id AND sp.schedule_id=schedules.id AND sp.contact_id=?)) LIMIT ?",
            "SELECT * FROM schedules WHERE account_id=? AND repeat<>'none' AND (repeat_until IS NULL OR repeat_until>=?-(CASE WHEN date_only=1 THEN 86400000 ELSE COALESCE(end_at-start_at,0) END)) AND start_at<? AND (? IS NULL OR status=?) AND (? IS NULL OR EXISTS(SELECT 1 FROM schedule_participants sp WHERE sp.account_id=schedules.account_id AND sp.schedule_id=schedules.id AND sp.contact_id=?)) LIMIT ?",
        ] {
            let mut rows = sqlx::query_as::<_, ScheduleRow>(sql)
                .bind(account)
                .bind(input.from.as_millis())
                .bind(input.until.as_millis())
                .bind(status.as_deref())
                .bind(status.as_deref())
                .bind(input.contact_id.as_deref())
                .bind(input.contact_id.as_deref())
                .bind(budget.remaining())
                .fetch(&mut *tx);
            while let Some(row) = rows.try_next().await? {
                budget.candidate()?;
                let schedule = row.view();
                let mut occurrences =
                    project_schedule(&schedule, &input).map_err(projection_error)?;
                loop {
                    let occurrence = match input.order {
                        Order::Asc => occurrences.next(),
                        Order::Desc => occurrences.next_back(),
                    };
                    let Some(occurrence) = occurrence else {
                        break;
                    };
                    budget.evaluate()?;
                    if !selection.consider(Entry::Schedule {
                        occurrence_at: occurrence.at,
                        occurrence_end_at: occurrence.end_at,
                        schedule: ScheduleSummary::from(&schedule),
                    }) {
                        break;
                    }
                }
            }
        }
    }
    if input.kind != Kind::Schedule {
        let status = input.reminder_status.map(|value| super::spelling(&value));
        let mut rows = sqlx::query_as::<_, ReminderRow>("SELECT * FROM reminders WHERE account_id=? AND due_at>=? AND due_at<? AND (? IS NULL OR status=?) LIMIT ?")
            .bind(account).bind(input.from.as_millis()).bind(input.until.as_millis())
            .bind(status.as_deref()).bind(status.as_deref()).bind(budget.remaining())
            .fetch(&mut *tx);
        while let Some(row) = rows.try_next().await? {
            budget.candidate()?;
            let reminder = row.view();
            if reminder_matches(&reminder, &input) {
                budget.evaluate()?;
                selection.consider(Entry::Reminder {
                    reminder: ReminderSummary::from(&reminder),
                });
            }
        }
    }
    let (mut entries, more) = selection.finish();
    fill_participants(&mut tx, account, &mut entries).await?;
    tx.commit().await?;
    let next_cursor = if more {
        entries
            .last()
            .map(|last| key.encode(account, binding, revision, last.sort_key()))
            .transpose()?
    } else {
        None
    };
    Ok(Page {
        query: input.normalized(),
        read_at,
        revision,
        entries,
        next_cursor,
    })
}

/// 同一页只批量读取一次系列关联，全部场次与参与人仍来自同一数据库快照。
async fn fill_participants(
    connection: &mut SqliteConnection,
    account: &str,
    entries: &mut [Entry],
) -> Result<(), sqlx::Error> {
    let ids: Vec<_> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Schedule { schedule, .. } => Some(schedule.id.clone()),
            Entry::Reminder { .. } => None,
        })
        .collect();
    let participants = super::contacts::participants_for(connection, account, &ids).await?;
    for entry in entries {
        if let Entry::Schedule { schedule, .. } = entry {
            schedule.participants = participants.get(&schedule.id).cloned().unwrap_or_default();
        }
    }
    Ok(())
}

fn invalid_query(problem: QueryProblem) -> ApiError {
    if problem == QueryProblem::InvalidCursor {
        cursor::invalid()
    } else {
        ApiError::invalid(problem.to_string())
    }
}

fn projection_error(error: ProjectionError) -> ApiError {
    match error {
        ProjectionError::InvalidQuery(problem) => invalid_query(problem),
        ProjectionError::UnsupportedRange => too_complex(),
        ProjectionError::InvalidSchedule => {
            ApiError::internal("a saved schedule cannot be projected")
        }
    }
}

fn too_complex() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        codes::QUERY_TOO_COMPLEX,
        "the agenda query exceeds its computation budget; use a smaller window or filter",
    )
}

#[derive(Default)]
struct Budget {
    candidates: i64,
    evaluations: u64,
}

impl Budget {
    fn remaining(&self) -> i64 {
        CANDIDATE_LIMIT - self.candidates + 1
    }
    fn candidate(&mut self) -> Result<(), ApiError> {
        self.candidates += 1;
        if self.candidates > CANDIDATE_LIMIT {
            Err(too_complex())
        } else {
            Ok(())
        }
    }
    fn evaluate(&mut self) -> Result<(), ApiError> {
        self.evaluations += 1;
        if self.evaluations > EVALUATION_LIMIT {
            Err(too_complex())
        } else {
            Ok(())
        }
    }
}

struct Selection {
    heap: BinaryHeap<Ranked>,
    ascending: bool,
    page_size: usize,
    after: Option<SortKey>,
}

impl Selection {
    fn new(query: &Query, after: Option<SortKey>) -> Self {
        Self {
            heap: BinaryHeap::new(),
            ascending: query.order == Order::Asc,
            page_size: usize::from(query.page_size),
            after,
        }
    }
    /// 返回 false 时，同一系列后面的场次只会更远，无须继续展开。
    fn consider(&mut self, entry: Entry) -> bool {
        let key = entry.sort_key();
        if self.after.as_ref().is_some_and(|after| {
            if self.ascending {
                &key <= after
            } else {
                &key >= after
            }
        }) {
            return true;
        }
        if self.heap.len() > self.page_size
            && self.heap.peek().is_some_and(|worst| {
                if self.ascending {
                    key >= worst.key
                } else {
                    key <= worst.key
                }
            })
        {
            return false;
        }
        self.heap.push(Ranked {
            key,
            entry,
            ascending: self.ascending,
        });
        if self.heap.len() > self.page_size + 1 {
            self.heap.pop();
        }
        true
    }
    fn finish(self) -> (Vec<Entry>, bool) {
        let mut selected = self.heap.into_vec();
        selected.sort_by(|left, right| {
            if self.ascending {
                left.key.cmp(&right.key)
            } else {
                right.key.cmp(&left.key)
            }
        });
        let more = selected.len() > self.page_size;
        selected.truncate(self.page_size);
        (selected.into_iter().map(|item| item.entry).collect(), more)
    }
}

struct Ranked {
    key: SortKey,
    entry: Entry,
    ascending: bool,
}
impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.ascending == other.ascending
    }
}
impl Eq for Ranked {}
impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> Ordering {
        self.ascending.cmp(&other.ascending).then_with(|| {
            if self.ascending {
                self.key.cmp(&other.key)
            } else {
                other.key.cmp(&self.key)
            }
        })
    }
}

#[cfg(test)]
mod tests;
