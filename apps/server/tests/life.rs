//! 真实 HTTP 验证采纳原子性、原文同步边界与租约恢复；只使用一次性账户和数据目录。
mod common;

use assemble_protocol::primitives::{Platform, Timestamp};
use common::*;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

async fn call(
    f: &Fixture,
    d: &Registered,
    method: Method,
    path: &str,
    body: Value,
) -> reqwest::Response {
    reqwest::Client::new()
        .request(method, format!("{}{path}", f.server.origin.as_str()))
        .bearer_auth(d.token.expose())
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn post(f: &Fixture, d: &Registered, path: &str, body: Value) -> Value {
    let response = call(f, d, Method::POST, path, body).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

async fn capture(f: &Fixture, d: &Registered, key: &str, text: &str) -> Value {
    post(f,d,"/v1/life/captures",json!({"requestId":key,"text":text,"recordedAt":Timestamp::now(),"timezone":"Asia/Shanghai"})).await
}

async fn claim(f: &Fixture, d: &Registered, key: &str, manual: bool) -> Value {
    post(
        f,
        d,
        "/v1/life/reviews/claim",
        json!({"requestId":key,"manual":manual}),
    )
    .await["claim"]
        .clone()
}

#[tokio::test]
async fn proposal_effect_and_required_audit_commit_atomically_and_retry_once() {
    let mut f = fixture().await;
    let d = register(&f, 'a', "整理设备", Platform::Macos).await;
    let source = capture(&f, &d, "source", "明天整理纸质资料").await;
    let claimed = claim(&f, &d, "review-one", true).await;
    let review = claimed["review"]["id"].as_str().unwrap();
    let result=post(&f,&d,&format!("/v1/life/reviews/{review}/result"),json!({
        "requestId":"result-one","fence":claimed["lease"]["fence"],
        "result":{"facts":[{"text":"需要整理资料","sourceIds":[source["id"]]}],"questions":[],"suggestions":[{
            "actionId":"organize-papers","sourceIds":[source["id"]],"action":{"kind":"task","content":{"title":"整理资料","notes":null,"plannedDate":"2027-01-02","dueAt":null}}
        }]}
    })).await;
    let proposal = result["proposals"][0]["id"].as_str().unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM life_tasks")
            .fetch_one(&f.server.state.pool)
            .await
            .unwrap(),
        0
    );
    sqlx::query("CREATE TRIGGER test_life_audit_failure BEFORE INSERT ON audit_log WHEN NEW.action='life.proposal.applied' BEGIN SELECT RAISE(ABORT,'synthetic audit failure'); END")
        .execute(&f.server.state.pool).await.unwrap();
    let body = json!({"requestId":"accept-one","version":1});
    let path = format!("/v1/life/proposals/{proposal}/apply");
    assert_eq!(
        call(&f, &d, Method::POST, &path, body.clone())
            .await
            .status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM life_tasks")
            .fetch_one(&f.server.state.pool)
            .await
            .unwrap(),
        0
    );
    let data: String = sqlx::query_scalar("SELECT data FROM life_proposals WHERE id=?")
        .bind(proposal)
        .fetch_one(&f.server.state.pool)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&data).unwrap()["status"],
        "pending"
    );
    sqlx::query("DROP TRIGGER test_life_audit_failure")
        .execute(&f.server.state.pool)
        .await
        .unwrap();
    let first = post(&f, &d, &path, body.clone()).await;
    assert_eq!(post(&f, &d, &path, body).await, first);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM life_tasks")
            .fetch_one(&f.server.state.pool)
            .await
            .unwrap(),
        1
    );
    let actor: Option<String> =
        sqlx::query_scalar("SELECT device_id FROM audit_log WHERE action='life.proposal.applied'")
            .fetch_one(&f.server.state.pool)
            .await
            .unwrap();
    assert_eq!(actor.as_deref(), Some(d.device.id.as_str()));
    let data: String = sqlx::query_scalar("SELECT data FROM life_tasks")
        .fetch_one(&f.server.state.pool)
        .await
        .unwrap();
    let task: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(task["plannedDate"], "2027-01-02");
    assert!(task["dueAt"].is_null());
    f.server.stop().await;
}

#[tokio::test]
async fn capture_cutoff_tombstone_and_input_snapshots_do_not_preserve_deleted_original() {
    let mut f = fixture().await;
    let d = register(&f, 'a', "采集设备", Platform::Ios).await;
    let first = capture(&f, &d, "one", "原始私人文字").await;
    let second = capture(&f, &d, "two", "第二条").await;
    let claimed = claim(&f, &d, "capture-review", true).await;
    let changed=call(&f,&d,Method::POST,"/v1/life/captures",json!({"requestId":"one","text":"不同文字","recordedAt":first["recordedAt"],"timezone":"Asia/Shanghai"})).await;
    assert_eq!(changed.status(), StatusCode::CONFLICT);
    let page = call(
        &f,
        &d,
        Method::GET,
        "/v1/life/captures?pageSize=1",
        Value::Null,
    )
    .await
    .json::<Value>()
    .await
    .unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["through"], second["sequence"]);
    let source = first["id"].as_str().unwrap();
    let deleted = call(
        &f,
        &d,
        Method::DELETE,
        &format!("/v1/life/captures/{source}"),
        json!({"version":1}),
    )
    .await
    .json::<Value>()
    .await
    .unwrap();
    assert_eq!(deleted["text"], "");
    assert!(!deleted["deletedAt"].is_null());
    let stale = format!(
        "/v1/life/captures?after=1&through={}&pageSize=1",
        second["sequence"]
    );
    assert_eq!(
        call(&f, &d, Method::GET, &stale, Value::Null)
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            &f,
            &d,
            Method::GET,
            &format!("/v1/life/captures/{source}"),
            Value::Null
        )
        .await
        .status(),
        StatusCode::NOT_FOUND
    );
    let review = claimed["review"]["id"].as_str().unwrap();
    let old_inputs = format!(
        "/v1/life/reviews/{review}/inputs?fence={}",
        claimed["lease"]["fence"]
    );
    assert_eq!(
        call(&f, &d, Method::GET, &old_inputs, Value::Null)
            .await
            .status(),
        StatusCode::CONFLICT
    );
    let columns: Vec<(i64, String, String, i64, Option<String>, i64)> =
        sqlx::query_as("PRAGMA table_info(life_review_inputs)")
            .fetch_all(&f.server.state.pool)
            .await
            .unwrap();
    assert_eq!(
        columns.iter().map(|row| row.1.as_str()).collect::<Vec<_>>(),
        vec!["review_id", "capture_id", "version", "position"]
    );
    let raw: String = sqlx::query_scalar("SELECT data FROM life_captures WHERE id=?")
        .bind(source)
        .fetch_one(&f.server.state.pool)
        .await
        .unwrap();
    assert!(!raw.contains("原始私人文字"));
    f.server.stop().await;
}

#[tokio::test]
async fn expired_manual_lease_is_recovered_by_fresh_claim_and_old_worker_is_fenced() {
    let mut f = fixture().await;
    let d = register(&f, 'a', "执行器", Platform::Macos).await;
    let other = register(&f, 'b', "同账户另一设备", Platform::Windows).await;
    capture(&f, &d, "lease-source", "需要读的原文").await;
    let first = claim(&f, &d, "lease-original", true).await;
    let review = first["review"]["id"].as_str().unwrap();
    let path = format!(
        "/v1/life/reviews/{review}/inputs?fence={}",
        first["lease"]["fence"]
    );
    assert_eq!(
        call(&f, &other, Method::GET, &path, Value::Null)
            .await
            .status(),
        StatusCode::CONFLICT
    );
    sqlx::query("UPDATE life_reviews SET lease_until=0 WHERE id=?")
        .bind(review)
        .execute(&f.server.state.pool)
        .await
        .unwrap();
    let resumed = claim(&f, &other, "lease-resume", false).await;
    assert_eq!(resumed["review"]["id"], review);
    assert!(
        resumed["lease"]["fence"].as_i64().unwrap() > first["lease"]["fence"].as_i64().unwrap()
    );
    let heartbeat = format!("/v1/life/reviews/{review}/heartbeat");
    assert_eq!(
        call(
            &f,
            &d,
            Method::POST,
            &heartbeat,
            json!({"fence":first["lease"]["fence"]})
        )
        .await
        .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(
            &f,
            &other,
            Method::POST,
            &heartbeat,
            json!({"fence":resumed["lease"]["fence"]})
        )
        .await
        .status(),
        StatusCode::OK
    );
    f.server.stop().await;
}
