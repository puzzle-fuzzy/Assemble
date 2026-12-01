//! 通过隔离服务的真实 HTTP 验证按日期补记；来源版本与增量整理进度互不冒用。
#![allow(clippy::pedantic)]

mod common;

use assemble_client::{Client, RequestOptions};
use assemble_protocol::primitives::{Platform, Timestamp};
use assemble_store::secret::SecretString;
use chrono::{FixedOffset, TimeDelta, Utc};
use common::*;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;

const SELECTED: &str = "/v1/life/reviews/selected";

async fn call(
    fixture: &Fixture,
    device: &Registered,
    method: Method,
    path: &str,
    body: Value,
) -> reqwest::Response {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .request(method, format!("{}{path}", fixture.server.origin.as_str()))
        .bearer_auth(device.token.expose())
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn post(fixture: &Fixture, device: &Registered, path: &str, body: Value) -> Value {
    let response = call(fixture, device, Method::POST, path, body).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    response.json().await.unwrap()
}

async fn rejected(
    fixture: &Fixture,
    device: &Registered,
    path: &str,
    body: Value,
    status: StatusCode,
    code: &str,
) {
    let response = call(fixture, device, Method::POST, path, body).await;
    assert_eq!(response.status(), status);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let error: Value = response.json().await.unwrap();
    assert_eq!(error["error"]["code"], code);
}

fn slot_date(days_ago: i64) -> String {
    let today = Utc::now()
        .with_timezone(&FixedOffset::east_opt(8 * 60 * 60).unwrap())
        .date_naive();
    (today - TimeDelta::days(days_ago)).to_string()
}

async fn capture(fixture: &Fixture, device: &Registered, key: &str, text: &str) -> Value {
    post(
        fixture,
        device,
        "/v1/life/captures",
        json!({
            "requestId":key, "text":text, "recordedAt":Timestamp::now(),
            "timezone":"Asia/Shanghai"
        }),
    )
    .await
}

fn result(sources: &[Value]) -> Value {
    json!({
        "facts":sources.iter().map(|source| json!({
            "text":source["text"], "sourceIds":[source["id"]]
        })).collect::<Vec<_>>(),
        "questions":[], "suggestions":[]
    })
}

fn selected(key: &str, date: &str, sources: &[Value]) -> Value {
    json!({
        "requestId":key, "slotDate":date,
        "sources":sources.iter().map(|source| json!({
            "id":source["id"], "version":source["version"]
        })).collect::<Vec<_>>(),
        "result":result(sources)
    })
}

fn versions(sources: &[Value]) -> BTreeMap<String, i64> {
    sources
        .iter()
        .map(|source| {
            (
                source["id"].as_str().unwrap().to_owned(),
                source["version"].as_i64().unwrap(),
            )
        })
        .collect()
}

async fn frozen_versions(fixture: &Fixture, review: &Value) -> BTreeMap<String, i64> {
    sqlx::query_as::<_, (String, i64)>(
        "SELECT capture_id,version FROM life_review_inputs WHERE review_id=? ORDER BY capture_id",
    )
    .bind(review["review"]["id"].as_str().unwrap())
    .fetch_all(&fixture.server.state.pool)
    .await
    .unwrap()
    .into_iter()
    .collect()
}

async fn processed_through(fixture: &Fixture) -> i64 {
    sqlx::query_scalar(
        "SELECT s.processed_through FROM life_state s JOIN accounts a ON a.id=s.account_id WHERE a.username=?",
    )
    .bind(USERNAME)
    .fetch_one(&fixture.server.state.pool)
    .await
    .unwrap()
}

async fn selected_count(fixture: &Fixture) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM life_reviews WHERE slot_key LIKE 'selected:%'")
        .fetch_one(&fixture.server.state.pool)
        .await
        .unwrap()
}

async fn manual_inputs(fixture: &Fixture, device: &Registered, key: &str) -> (Value, Vec<Value>) {
    let claimed = post(
        fixture,
        device,
        "/v1/life/reviews/claim",
        json!({"requestId":key,"manual":true}),
    )
    .await["claim"]
        .clone();
    assert!(claimed.is_object());
    let id = claimed["review"]["id"].as_str().unwrap();
    let fence = claimed["lease"]["fence"].as_i64().unwrap();
    let mut captures = Vec::new();
    let mut after = 0;
    loop {
        let response = call(
            fixture,
            device,
            Method::GET,
            &format!("/v1/life/reviews/{id}/inputs?fence={fence}&after={after}&pageSize=1"),
            Value::Null,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let page: Value = response.json().await.unwrap();
        captures.extend(
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["capture"].clone()),
        );
        let Some(next) = page["nextAfter"].as_i64() else {
            break;
        };
        assert!(next > after);
        assert!(captures.len() <= 100);
        after = next;
    }
    (claimed, captures)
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
    let (request, verifier) = desktop_request('b', "隔离账户手机", Platform::Ios);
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
async fn selected_dates_keep_exact_sources_without_consuming_incremental_inputs() {
    let mut fixture = fixture().await;
    let device = register(&fixture, 'a', "补记设备", Platform::Macos).await;
    let first = capture(&fixture, &device, "source-first", "前天完成纸质资料整理").await;
    let second = capture(&fixture, &device, "source-second", "昨天寄出了资料").await;
    let third = capture(&fixture, &device, "source-third", "这条留给正常晚间整理").await;
    let first_date = slot_date(2);
    let second_date = slot_date(1);

    let first_review = post(
        &fixture,
        &device,
        SELECTED,
        selected(
            "selected-first-day",
            &first_date,
            std::slice::from_ref(&first),
        ),
    )
    .await;
    let second_review = post(
        &fixture,
        &device,
        SELECTED,
        selected(
            "selected-second-day",
            &second_date,
            std::slice::from_ref(&second),
        ),
    )
    .await;
    for (review, date, source) in [
        (&first_review, &first_date, &first),
        (&second_review, &second_date, &second),
    ] {
        assert_eq!(review["review"]["slotDate"], date.as_str());
        assert_eq!(review["review"]["manual"], true);
        assert_eq!(review["review"]["status"], "completed");
        assert_eq!(review["review"]["attempt"], 0);
        assert_eq!(review["review"]["inputThrough"], 0);
        assert_eq!(review["result"], result(std::slice::from_ref(source)));
        assert!(review["proposals"].as_array().unwrap().is_empty());
        assert_eq!(
            frozen_versions(&fixture, review).await,
            versions(std::slice::from_ref(source))
        );
    }
    assert_ne!(first_review["review"]["id"], second_review["review"]["id"]);
    assert_eq!(selected_count(&fixture).await, 2);
    assert_eq!(processed_through(&fixture).await, 0);

    let (claim, inputs) = manual_inputs(&fixture, &device, "normal-after-selected").await;
    let all = vec![first.clone(), second.clone(), third.clone()];
    assert_eq!(versions(&inputs), versions(&all));
    assert_eq!(inputs.len(), 3);
    assert_ne!(claim["review"]["id"], first_review["review"]["id"]);
    let path = format!(
        "/v1/life/reviews/{}/result",
        claim["review"]["id"].as_str().unwrap()
    );
    post(
        &fixture,
        &device,
        &path,
        json!({"requestId":"normal-complete","fence":claim["lease"]["fence"],"result":result(&inputs)}),
    )
    .await;
    let consumed = processed_through(&fixture).await;
    assert_eq!(consumed, third["sequence"].as_i64().unwrap());

    // 补记可重用已经整理过的当前原件，不能因增量水位而遗漏历史事实。
    let recent = post(
        &fixture,
        &device,
        SELECTED,
        selected(
            "selected-after-consumption",
            &slot_date(0),
            std::slice::from_ref(&first),
        ),
    )
    .await;
    assert_eq!(recent["result"], result(std::slice::from_ref(&first)));
    assert_eq!(
        frozen_versions(&fixture, &recent).await,
        versions(std::slice::from_ref(&first))
    );
    assert_eq!(processed_through(&fixture).await, consumed);
    let listing: Value = call(
        &fixture,
        &device,
        Method::GET,
        "/v1/life/reviews",
        Value::Null,
    )
    .await
    .json()
    .await
    .unwrap();
    for review in [&first_review, &second_review, &recent] {
        assert!(
            listing["items"]
                .as_array()
                .unwrap()
                .contains(&review["review"])
        );
    }
    fixture.server.stop().await;
}

#[tokio::test]
async fn selected_replay_is_stable_and_changed_content_conflicts_without_extra_effects() {
    let mut fixture = fixture().await;
    let device = register(&fixture, 'a', "幂等补记设备", Platform::Macos).await;
    let source = capture(&fixture, &device, "replay-source", "已完成资料归档").await;
    let body = selected("selected-stable", &slot_date(1), &[source]);
    let first = post(&fixture, &device, SELECTED, body.clone()).await;
    assert_eq!(post(&fixture, &device, SELECTED, body.clone()).await, first);
    let mut changed = body.clone();
    changed["result"]["facts"][0]["text"] = json!("改变了同一请求的事实正文");
    rejected(
        &fixture,
        &device,
        SELECTED,
        changed,
        StatusCode::CONFLICT,
        "LIFE_REQUEST_CONFLICT",
    )
    .await;
    let mut changed_date = body;
    changed_date["slotDate"] = json!(slot_date(2));
    rejected(
        &fixture,
        &device,
        SELECTED,
        changed_date,
        StatusCode::CONFLICT,
        "LIFE_REQUEST_CONFLICT",
    )
    .await;
    assert_eq!(selected_count(&fixture).await, 1);
    for query in [
        "SELECT count(*) FROM life_tasks",
        "SELECT count(*) FROM life_proposals",
    ] {
        let count: i64 = sqlx::query_scalar(query)
            .fetch_one(&fixture.server.state.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
    let audits: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action='life.review.saved' AND target=? AND device_id=?")
        .bind(first["review"]["id"].as_str().unwrap())
        .bind(&device.device.id)
        .fetch_one(&fixture.server.state.pool).await.unwrap();
    assert_eq!(audits, 1);
    assert_eq!(processed_through(&fixture).await, 0);
    fixture.server.stop().await;
}

#[tokio::test]
async fn selected_sources_reject_other_accounts_deleted_and_stale_versions() {
    let mut fixture = fixture().await;
    let owner = register(&fixture, 'a', "原账户设备", Platform::Ios).await;
    let outsider = other_account(&fixture).await;
    let source = capture(&fixture, &owner, "private-source", "账户私有事实").await;
    let other = capture(&fixture, &outsider, "outsider-source", "另一账户的事实").await;
    rejected(
        &fixture,
        &outsider,
        SELECTED,
        selected(
            "reject-other-account",
            &slot_date(1),
            std::slice::from_ref(&source),
        ),
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
    )
    .await;
    rejected(
        &fixture,
        &owner,
        SELECTED,
        selected("reject-foreign-source", &slot_date(1), &[other]),
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
    )
    .await;
    let edited = call(
        &fixture,
        &owner,
        Method::PUT,
        &format!("/v1/life/captures/{}", source["id"].as_str().unwrap()),
        json!({"version":source["version"],"text":"事实已更正","occurredAt":null}),
    )
    .await;
    assert_eq!(edited.status(), StatusCode::OK);
    let current: Value = edited.json().await.unwrap();
    rejected(
        &fixture,
        &owner,
        SELECTED,
        selected(
            "reject-stale-version",
            &slot_date(1),
            std::slice::from_ref(&source),
        ),
        StatusCode::CONFLICT,
        "LIFE_INPUT_CHANGED",
    )
    .await;
    let deleted = call(
        &fixture,
        &owner,
        Method::DELETE,
        &format!("/v1/life/captures/{}", current["id"].as_str().unwrap()),
        json!({"version":current["version"]}),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
    rejected(
        &fixture,
        &owner,
        SELECTED,
        selected("reject-deleted-source", &slot_date(1), &[current]),
        StatusCode::NOT_FOUND,
        "NOT_FOUND",
    )
    .await;
    assert_eq!(selected_count(&fixture).await, 0);
    fixture.server.stop().await;
}

#[tokio::test]
async fn source_changes_invalidate_selected_reviews_and_generic_retry_cannot_expand_them() {
    let mut fixture = fixture().await;
    let device = register(&fixture, 'a', "更正设备", Platform::Macos).await;
    let source = capture(&fixture, &device, "change-source", "先前说已寄出").await;
    let unselected = capture(&fixture, &device, "not-selected", "另一个尚未整理的原件").await;
    let body = selected(
        "selected-before-edit",
        &slot_date(1),
        std::slice::from_ref(&source),
    );
    let saved = post(&fixture, &device, SELECTED, body.clone()).await;
    let id = saved["review"]["id"].as_str().unwrap();
    rejected(
        &fixture,
        &device,
        &format!("/v1/life/reviews/{id}/retry"),
        json!({"version":saved["review"]["version"]}),
        StatusCode::CONFLICT,
        "LIFE_REVIEW_NOT_RETRYABLE",
    )
    .await;
    let response = call(
        &fixture,
        &device,
        Method::PUT,
        &format!("/v1/life/captures/{}", source["id"].as_str().unwrap()),
        json!({"version":source["version"],"text":"更正：还没有寄出","occurredAt":null}),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let corrected: Value = response.json().await.unwrap();
    let response = call(
        &fixture,
        &device,
        Method::GET,
        &format!("/v1/life/reviews/{id}"),
        Value::Null,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let invalid: Value = response.json().await.unwrap();
    assert_eq!(invalid["review"]["status"], "invalidated");
    assert!(invalid["result"].is_null());
    rejected(
        &fixture,
        &device,
        &format!("/v1/life/reviews/{id}/retry"),
        json!({"version":invalid["review"]["version"]}),
        StatusCode::CONFLICT,
        "LIFE_REVIEW_NOT_RETRYABLE",
    )
    .await;
    rejected(
        &fixture,
        &device,
        SELECTED,
        body,
        StatusCode::CONFLICT,
        "LIFE_INPUT_CHANGED",
    )
    .await;
    let corrected_review = post(
        &fixture,
        &device,
        SELECTED,
        selected(
            "selected-corrected",
            &slot_date(1),
            std::slice::from_ref(&corrected),
        ),
    )
    .await;
    assert_ne!(corrected_review["review"]["id"], id);
    assert_eq!(corrected_review["review"]["status"], "completed");
    let (claim, inputs) = manual_inputs(&fixture, &device, "normal-after-correction").await;
    assert_ne!(claim["review"]["id"], id);
    assert_ne!(claim["review"]["id"], corrected_review["review"]["id"]);
    assert_eq!(versions(&inputs), versions(&[corrected, unselected]));
    fixture.server.stop().await;
}

#[tokio::test]
async fn selected_requires_authentication_and_rejects_invalid_dates_or_unselected_facts() {
    let mut fixture = fixture().await;
    let anonymous = reqwest::Client::new()
        .post(format!("{}{SELECTED}", fixture.server.origin.as_str()))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(anonymous.headers()["cache-control"], "no-store");
    let device = register(&fixture, 'a', "验证设备", Platform::Ios).await;
    let source = capture(&fixture, &device, "shape-source", "指定来源").await;
    let outside = capture(&fixture, &device, "outside-source", "不在本次来源集合").await;
    let body = selected("reject-shape", &slot_date(1), std::slice::from_ref(&source));
    let mut invalid_bodies = Vec::new();
    let mut outside_fact = body.clone();
    outside_fact["result"]["facts"][0]["sourceIds"] = json!([outside["id"]]);
    invalid_bodies.push(outside_fact);
    let mut empty = body.clone();
    empty["sources"] = json!([]);
    invalid_bodies.push(empty);
    let mut duplicated = body.clone();
    duplicated["sources"] = json!([body["sources"][0], body["sources"][0]]);
    invalid_bodies.push(duplicated);
    let mut future = body.clone();
    future["slotDate"] = json!(slot_date(-1));
    invalid_bodies.push(future);
    let mut malformed = body.clone();
    malformed["slotDate"] = json!("2026-02-30");
    invalid_bodies.push(malformed);
    let mut no_facts = body.clone();
    no_facts["result"]["facts"] = json!([]);
    invalid_bodies.push(no_facts);
    let mut suggested = body;
    suggested["result"]["suggestions"] = json!([{
        "actionId":"not-an-arrangement-entry","sourceIds":[source["id"]],
        "action":{"kind":"task","content":{"title":"此入口不创建推断提案"}}
    }]);
    invalid_bodies.push(suggested);
    for body in invalid_bodies {
        rejected(
            &fixture,
            &device,
            SELECTED,
            body,
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST",
        )
        .await;
    }
    assert_eq!(selected_count(&fixture).await, 0);
    assert_eq!(processed_through(&fixture).await, 0);
    fixture.server.stop().await;
}

#[tokio::test]
async fn selected_review_sources_request_receipt_and_required_audit_commit_together() {
    let mut fixture = fixture().await;
    let device = register(&fixture, 'a', "事务验收设备", Platform::Macos).await;
    let source = capture(&fixture, &device, "audit-source", "这一事实只保存一次").await;
    let body = selected("selected-audit-retry", &slot_date(1), &[source]);
    sqlx::query("CREATE TRIGGER test_selected_audit_failure BEFORE INSERT ON audit_log WHEN NEW.action='life.review.saved' BEGIN SELECT RAISE(ABORT,'synthetic audit failure'); END")
        .execute(&fixture.server.state.pool).await.unwrap();
    let response = call(&fixture, &device, Method::POST, SELECTED, body.clone()).await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(selected_count(&fixture).await, 0);
    for query in [
        "SELECT count(*) FROM life_review_inputs",
        "SELECT count(*) FROM life_requests WHERE request_id='selected-audit-retry'",
        "SELECT count(*) FROM audit_log WHERE action='life.review.saved'",
    ] {
        let count: i64 = sqlx::query_scalar(query)
            .fetch_one(&fixture.server.state.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
    sqlx::query("DROP TRIGGER test_selected_audit_failure")
        .execute(&fixture.server.state.pool)
        .await
        .unwrap();
    let saved = post(&fixture, &device, SELECTED, body.clone()).await;
    assert_eq!(post(&fixture, &device, SELECTED, body).await, saved);
    assert_eq!(selected_count(&fixture).await, 1);
    assert_eq!(frozen_versions(&fixture, &saved).await.len(), 1);
    assert_eq!(processed_through(&fixture).await, 0);
    fixture.server.stop().await;
}
