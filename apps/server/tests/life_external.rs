//! 通过真实 HTTP 与客户端独立验证跨账户、并发执行与来源变化后的效果边界。
#![allow(clippy::pedantic)]

mod common;

use assemble_client::{Client, RequestOptions};
use assemble_protocol::life::{
    Capture, CaptureCreate, CaptureQuery, CaptureUpdate, Finding, LifeAction, ProposalApply,
    ProposalStatus, ReviewClaimInput, ReviewInputQuery, ReviewResult, ReviewStatus, ReviewSubmit,
    Suggestion, TaskContent,
};
use assemble_protocol::primitives::{Platform, Timestamp};
use assemble_protocol::schedule::ReminderContent;
use assemble_store::secret::SecretString;
use common::*;
use reqwest::StatusCode;
use tokio_util::sync::CancellationToken;

async fn captured(client: &Registered, key: &str) -> (CaptureCreate, Capture) {
    let input = CaptureCreate {
        request_id: key.into(),
        text: "今天已完成方案。明天发出，时间尚未确定。".into(),
        recorded_at: Timestamp::now(),
        occurred_at: None,
        timezone: "Asia/Shanghai".into(),
    };
    let saved = client
        .life_capture_create(&input, &client.options())
        .await
        .unwrap();
    (input, saved)
}

fn manual(key: &str) -> ReviewClaimInput {
    ReviewClaimInput {
        request_id: key.into(),
        manual: true,
        slot_date: None,
    }
}

fn review_result(source: &Capture) -> ReviewResult {
    ReviewResult {
        facts: vec![Finding {
            text: "方案已完成。".into(),
            source_ids: vec![source.id.clone()],
        }],
        suggestions: vec![Suggestion {
            action_id: "send-the-proposal".into(),
            source_ids: vec![source.id.clone()],
            action: LifeAction::Task(TaskContent {
                title: "发出方案".into(),
                notes: None,
                planned_date: Some("2026-12-02".into()),
                due_at: None,
            }),
        }],
        questions: vec!["发给谁？".into()],
    }
}

async fn other_account(fixture: &Fixture) -> Registered {
    assemble_server::accounts::create(
        &fixture.server.state.pool,
        "bob",
        "Bob",
        SecretString::new(PASSWORD),
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE accounts SET email='bob@example.test',email_verified_at=1 WHERE username='bob'",
    )
    .execute(&fixture.server.state.pool)
    .await
    .unwrap();
    let browser = Browser::new(fixture.server.origin.as_str());
    try_login(&browser, "bob", PASSWORD, "").await;
    let (request, verifier) = desktop_request('b', "Bob phone", Platform::Ios);
    let code = code_from(&authorize(&browser, &request, "allow").await, &request);
    let client = Client::new(fixture.server.origin.clone()).unwrap();
    let cancel = CancellationToken::new();
    let (response, token) = client
        .exchange(
            &exchange_input(&request, &verifier, code),
            &RequestOptions::new(&cancel),
        )
        .await
        .unwrap();
    client.set_bearer(Some(token.clone()));
    Registered {
        client,
        token,
        device: response.device,
        cancel,
    }
}

#[tokio::test]
async fn changed_pages_restart_and_deleted_sources_do_not_resurrect_or_cross_accounts() {
    let fixture = fixture().await;
    let owner = register(&fixture, 'p', "owner", Platform::Ios).await;
    let outsider = other_account(&fixture).await;
    let (input, saved) = captured(&owner, "phone-capture-1").await;
    assert_eq!(
        owner
            .life_capture_create(&input, &owner.options())
            .await
            .unwrap()
            .id,
        saved.id
    );
    let page = owner
        .life_capture_list(&CaptureQuery::default(), &owner.options())
        .await
        .unwrap();
    let changed = owner
        .life_capture_update(
            &saved.id,
            &CaptureUpdate {
                version: saved.version,
                text: "更正：方案还在修改。".into(),
                occurred_at: None,
            },
            &owner.options(),
        )
        .await
        .unwrap();
    let error = owner
        .life_capture_list(
            &CaptureQuery {
                after: 0,
                through: Some(page.through),
                page_size: 100,
            },
            &owner.options(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::CONFLICT.as_u16()));
    let error = outsider
        .life_capture_get(&saved.id, &outsider.options())
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::NOT_FOUND.as_u16()));
    let deleted = owner
        .life_capture_remove(&saved.id, changed.version, &owner.options())
        .await
        .unwrap();
    assert!(deleted.deleted_at.is_some());
    assert!(deleted.text.is_empty());
    let error = owner
        .life_capture_create(&input, &owner.options())
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::NOT_FOUND.as_u16()));
    let page = owner
        .life_capture_list(&CaptureQuery::default(), &owner.options())
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.items[0].text.is_empty());
    assert!(
        outsider
            .life_capture_list(&CaptureQuery::default(), &outsider.options())
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

#[tokio::test]
async fn source_changes_block_a_running_worker_and_revoke_its_old_suggestions() {
    let fixture = fixture().await;
    let worker = register(&fixture, 'p', "worker", Platform::Macos).await;
    let editor = register(&fixture, 'q', "phone", Platform::Ios).await;
    let (_, source) = captured(&editor, "capture-race").await;
    let claim = worker
        .life_review_claim(&manual("manual-before-edit"), &worker.options())
        .await
        .unwrap()
        .claim
        .unwrap();
    let inputs = worker
        .life_review_inputs(
            &claim.review.id,
            &ReviewInputQuery {
                fence: claim.lease.fence,
                after: 0,
                page_size: 100,
            },
            &worker.options(),
        )
        .await
        .unwrap();
    assert_eq!(inputs.items.len(), 1);
    assert_eq!(inputs.items[0].capture.version, source.version);
    editor
        .life_capture_update(
            &source.id,
            &CaptureUpdate {
                version: source.version,
                text: "刚才说错，方案尚未完成。".into(),
                occurred_at: None,
            },
            &editor.options(),
        )
        .await
        .unwrap();
    let error = worker
        .life_review_submit(
            &claim.review.id,
            &ReviewSubmit {
                request_id: "stale-result".into(),
                fence: claim.lease.fence,
                result: review_result(&source),
            },
            &worker.options(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::CONFLICT.as_u16()));
    let detail = worker
        .life_review_get(&claim.review.id, &worker.options())
        .await
        .unwrap();
    assert_eq!(detail.review.status, ReviewStatus::Invalidated);
    assert!(detail.result.is_none());
    assert!(detail.proposals.is_empty());
    assert!(
        worker
            .life_task_list(&worker.options())
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

#[tokio::test]
async fn result_is_only_a_proposal_and_partial_acceptance_survives_source_removal() {
    let fixture = fixture().await;
    let worker = register(&fixture, 'p', "worker", Platform::Macos).await;
    let (_, source) = captured(&worker, "capture-effects").await;
    let claim = worker
        .life_review_claim(&manual("manual-effects"), &worker.options())
        .await
        .unwrap()
        .claim
        .unwrap();
    let mut result = review_result(&source);
    result.suggestions.push(Suggestion {
        action_id: "explicit-reminder".into(),
        source_ids: vec![source.id.clone()],
        action: LifeAction::Reminder(ReminderContent {
            title: "核对附件".into(),
            due_at: Timestamp::from_millis(Timestamp::now().as_millis() + 3_600_000).unwrap(),
            notes: None,
        }),
    });
    let submitted = worker
        .life_review_submit(
            &claim.review.id,
            &ReviewSubmit {
                request_id: "submit-effects".into(),
                fence: claim.lease.fence,
                result,
            },
            &worker.options(),
        )
        .await
        .unwrap();
    assert_eq!(submitted.proposals.len(), 2);
    assert!(
        submitted
            .proposals
            .iter()
            .all(|p| p.status == ProposalStatus::Pending)
    );
    assert!(
        worker
            .life_task_list(&worker.options())
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let first = submitted
        .proposals
        .iter()
        .find(|p| matches!(p.action, LifeAction::Task(_)))
        .unwrap();
    let second = submitted
        .proposals
        .iter()
        .find(|p| matches!(p.action, LifeAction::Reminder(_)))
        .unwrap();
    let accept = ProposalApply {
        request_id: "accept-task".into(),
        version: first.version,
    };
    let applied = worker
        .life_proposal_apply(&first.id, &accept, &worker.options())
        .await
        .unwrap();
    assert_eq!(
        worker
            .life_proposal_apply(&first.id, &accept, &worker.options())
            .await
            .unwrap()
            .resource_id,
        applied.resource_id
    );
    assert_eq!(
        worker
            .life_task_list(&worker.options())
            .await
            .unwrap()
            .items
            .len(),
        1
    );
    worker
        .life_capture_remove(&source.id, source.version, &worker.options())
        .await
        .unwrap();
    let error = worker
        .life_proposal_apply(
            &second.id,
            &ProposalApply {
                request_id: "late-accept".into(),
                version: second.version,
            },
            &worker.options(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::CONFLICT.as_u16()));
    let tasks = worker.life_task_list(&worker.options()).await.unwrap();
    assert_eq!(tasks.items.len(), 1);
    assert_eq!(tasks.items[0].id, applied.resource_id);
    let reminders: i64 = sqlx::query_scalar("SELECT count(*) FROM reminders")
        .fetch_one(&fixture.server.state.pool)
        .await
        .unwrap();
    assert_eq!(reminders, 0);
}

#[tokio::test]
async fn two_manual_requests_share_one_account_executor_and_do_not_consume_input_twice() {
    let fixture = fixture().await;
    let first = register(&fixture, 'p', "first worker", Platform::Macos).await;
    let second = register(&fixture, 'q', "second worker", Platform::Macos).await;
    let (_, source) = captured(&first, "parallel-source").await;
    let claim = first
        .life_review_claim(&manual("manual-a"), &first.options())
        .await
        .unwrap()
        .claim
        .unwrap();
    assert!(
        second
            .life_review_claim(&manual("manual-b"), &second.options())
            .await
            .unwrap()
            .claim
            .is_none()
    );
    first
        .life_review_submit(
            &claim.review.id,
            &ReviewSubmit {
                request_id: "submit-a".into(),
                fence: claim.lease.fence,
                result: review_result(&source),
            },
            &first.options(),
        )
        .await
        .unwrap();
    let after = second
        .life_review_claim(
            &ReviewClaimInput {
                request_id: "resume-b".into(),
                manual: false,
                slot_date: None,
            },
            &second.options(),
        )
        .await
        .unwrap();
    if let Some(after) = after.claim {
        let inputs = second
            .life_review_inputs(
                &after.review.id,
                &ReviewInputQuery {
                    fence: after.lease.fence,
                    after: 0,
                    page_size: 100,
                },
                &second.options(),
            )
            .await
            .unwrap();
        assert!(
            inputs.items.is_empty(),
            "a completed input must not become a second proposal batch"
        );
    }
}
