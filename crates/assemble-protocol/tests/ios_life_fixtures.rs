//! 私有随手记与每日整理的手机样本，由 Rust 线上类型生成，Swift 不手改 JSON。
use std::path::PathBuf;

use assemble_protocol::life::{
    Capture, CaptureCreate, CapturePage, CaptureUpdate, ClaimedReview, Finding, LifeAction,
    Proposal, ProposalApplied, ProposalApply, ProposalStatus, Review, ReviewClaim,
    ReviewClaimInput, ReviewDetail, ReviewFail, ReviewFailureCode, ReviewInput, ReviewInputs,
    ReviewLease, ReviewList, ReviewResult, ReviewStatus, ReviewSubmit, Suggestion, Task,
    TaskContent, TaskCreate, TaskList, TaskStatus, TaskUpdate,
};
use assemble_protocol::primitives::Timestamp;
use assemble_protocol::schedule::{ReminderContent, Repeat, ScheduleContent};
use serde_json::{Value, json};

fn at(value: &str) -> Timestamp {
    serde_json::from_value(json!(value)).expect("valid fixture time")
}

fn capture() -> Capture {
    Capture {
        id: "capture-1".into(),
        version: 2,
        sequence: 3,
        text: "今天完成了方案。明天发出去。\n地点：杭州。🐟".into(),
        recorded_at: at("2026-12-01T08:00:00.000Z"),
        occurred_at: Some(at("2026-12-01T07:30:00.000Z")),
        timezone: "Asia/Shanghai".into(),
        created_at: at("2026-12-01T08:00:01.000Z"),
        updated_at: at("2026-12-01T08:05:00.000Z"),
        deleted_at: None,
    }
}

fn task_content() -> TaskContent {
    TaskContent {
        title: "发出方案".into(),
        notes: Some("核对附件，不虚构具体时刻".into()),
        planned_date: Some("2026-12-02".into()),
        due_at: None,
    }
}

fn review(status: ReviewStatus, manual: bool) -> Review {
    Review {
        id: if manual {
            "review-manual"
        } else {
            "review-daily"
        }
        .into(),
        version: 3,
        slot_date: "2026-12-01".into(),
        manual,
        due_at: at("2026-12-01T10:00:00.000Z"),
        status,
        attempt: 1,
        input_through: 4,
        created_at: at("2026-12-01T10:00:01.000Z"),
        updated_at: at("2026-12-01T10:00:03.000Z"),
        error_code: (status == ReviewStatus::Failed).then(|| "externalUnavailable".into()),
    }
}

fn result() -> ReviewResult {
    let actions = [
        LifeAction::Task(task_content()),
        LifeAction::Reminder(ReminderContent {
            title: "出门前核对材料".into(),
            due_at: at("2026-12-02T00:00:00.000Z"),
            notes: Some("明确提醒请求的样本".into()),
        }),
        LifeAction::Schedule(ScheduleContent {
            title: "约定的会面".into(),
            location: None,
            start_at: at("2026-12-04T07:00:00.000Z").into(),
            end_at: Some(at("2026-12-04T08:00:00.000Z")),
            repeat: Repeat::None,
            repeat_until: None,
            remind_before: Some(30),
            notes: None,
        }),
    ];
    ReviewResult {
        facts: vec![Finding {
            text: "已完成方案，明天需发出。".into(),
            source_ids: vec!["capture-1".into()],
        }],
        suggestions: actions
            .into_iter()
            .enumerate()
            .map(|(index, action)| Suggestion {
                action_id: format!("action-{index}"),
                source_ids: vec!["capture-1".into()],
                action,
            })
            .collect(),
        questions: vec!["方案需要发给谁？".into()],
    }
}

fn sample() -> Value {
    let captured = capture();
    let tombstone = Capture {
        id: "capture-deleted".into(),
        version: 2,
        sequence: 4,
        text: String::new(),
        deleted_at: Some(at("2026-12-01T09:00:00.000Z")),
        ..captured.clone()
    };
    let lease = ReviewLease {
        fence: 7,
        expires_at: at("2026-12-01T10:05:01.000Z"),
    };
    let proposals: Vec<Proposal> = [
        ProposalStatus::Pending,
        ProposalStatus::Applied,
        ProposalStatus::Dismissed,
        ProposalStatus::Invalidated,
    ]
    .into_iter()
    .enumerate()
    .map(|(index, status)| Proposal {
        id: format!("proposal-{index}"),
        review_id: "review-daily".into(),
        action_id: format!("action-{index}"),
        version: 2,
        status,
        action: LifeAction::Task(task_content()),
    })
    .collect();
    let task = Task {
        id: "task-1".into(),
        version: 1,
        status: TaskStatus::Open,
        content: task_content(),
        created_at: captured.created_at,
        updated_at: captured.updated_at,
    };
    json!({
        "captureCreate": CaptureCreate { request_id: "phone-capture-1".into(), text: captured.text.clone(),
            recorded_at: captured.recorded_at, occurred_at: captured.occurred_at, timezone: captured.timezone.clone() },
        "captureUpdate": CaptureUpdate { version: 1, text: captured.text.clone(), occurred_at: captured.occurred_at },
        "capture": captured,
        "capturePages": [CapturePage { items: vec![captured.clone()], through: 4, next_after: Some(3) },
            CapturePage { items: vec![tombstone], through: 4, next_after: None }],
        "reviewClaimInputs": [ReviewClaimInput { request_id: "daily-trigger-1".into(), manual: false, slot_date: None },
            ReviewClaimInput { request_id: "manual-trigger-1".into(), manual: true, slot_date: Some("2026-12-01".into()) }],
        "claims": [ReviewClaim { claim: None }, ReviewClaim { claim: Some(ClaimedReview { review: review(ReviewStatus::Running, false), lease: lease.clone() }) }],
        "lease": lease,
        "reviews": ReviewList { items: [ReviewStatus::Queued, ReviewStatus::Running, ReviewStatus::Completed,
            ReviewStatus::Failed, ReviewStatus::Invalidated].into_iter().map(|status| review(status, false)).chain([review(ReviewStatus::Completed, true)]).collect() },
        "inputs": ReviewInputs { items: vec![ReviewInput { position: 1, capture: captured.clone() }], through: 4, next_after: None },
        "reviewSubmit": ReviewSubmit { request_id: "submit-daily-1".into(), fence: 7, result: result() },
        "reviewDetails": [ReviewDetail { review: review(ReviewStatus::Completed, false), result: Some(result()), proposals: proposals.clone() },
            ReviewDetail { review: review(ReviewStatus::Invalidated, false), result: None, proposals: vec![] }],
        "reviewFailureInputs": ([ReviewFailureCode::ExternalUnavailable, ReviewFailureCode::InvalidResult,
            ReviewFailureCode::Cancelled].into_iter().map(|error_code| ReviewFail { fence: 7, error_code }).collect::<Vec<_>>()),
        "taskCreate": TaskCreate { request_id: "task-create-1".into(), content: task_content() },
        "taskUpdate": TaskUpdate { version: 1, status: TaskStatus::Done, content: task_content() },
        "tasks": TaskList { items: vec![task.clone(), Task { status: TaskStatus::Done, version: 2, ..task }] },
        "proposalApply": ProposalApply { request_id: "accept-proposal-1".into(), version: 2 },
        "proposalApplied": ProposalApplied { proposal: proposals[1].clone(), resource_kind: "task".into(), resource_id: "task-1".into() },
    })
}

#[test]
fn the_life_phone_fixtures_match_the_wire_format() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/ios/Fixtures/life.json");
    let rendered = format!("{}\n", serde_json::to_string_pretty(&sample()).unwrap());
    if std::env::var_os("ASSEMBLE_UPDATE_FIXTURES").is_some_and(|value| value == "1") {
        std::fs::write(&path, rendered).unwrap();
    } else {
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            rendered,
            "life protocol changed; refresh phone fixtures with ASSEMBLE_UPDATE_FIXTURES=1"
        );
    }
}
