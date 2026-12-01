//! 经真实 MCP 协议与一次性服务验证文字整理闭环、显式重试和完整分页。
mod support;

use assemble_mcp::{
    server::{self, Assistant},
    session::{Session, Stored},
};
use assemble_store::secret::MemorySecretStore;
use rmcp::{
    ServiceExt,
    model::CallToolRequestParams,
    service::{RoleClient, RunningService},
};
use serde_json::{Value, json};
use std::sync::Arc;
use support::*;

type Client = RunningService<RoleClient, ()>;
async fn connected(fixture: &Fixture) -> Client {
    let device = register(
        &fixture.server,
        &browser(&fixture.server),
        'p',
        ASSISTANT,
        common::USERNAME,
    )
    .await;
    let me = device.me(&device.options()).await.unwrap();
    let store = Arc::new(MemorySecretStore::new());
    let session = Session::new(fixture.server.origin.clone(), ASSISTANT, store);
    session
        .save(&Stored {
            token: device.token.clone(),
            account: me.account,
            device: me.device,
        })
        .unwrap();
    let (client, service) = tokio::io::duplex(1024 * 1024);
    tokio::spawn(async move {
        let (read, write) = tokio::io::split(service);
        let _ = server::serve_on(Assistant::new(session), read, write).await;
    });
    let (read, write) = tokio::io::split(client);
    ().serve((read, write)).await.unwrap()
}
async fn invoke(client: &Client, name: &str, arguments: Value) -> (bool, String) {
    let result = client
        .call_tool(
            CallToolRequestParams::new(name.to_owned())
                .with_arguments(arguments.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    let value = serde_json::to_value(&result).unwrap();
    let text = value["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (result.is_error == Some(true), text)
}
async fn ok(client: &Client, name: &str, arguments: Value) -> Value {
    let (error, text) = invoke(client, name, arguments).await;
    assert!(!error, "{name}: {text}");
    serde_json::from_str(&text).unwrap_or_else(|_| json!(text))
}
async fn denied(client: &Client, name: &str, arguments: Value) -> String {
    let (error, text) = invoke(client, name, arguments).await;
    assert!(error, "{name}: {text}");
    text
}

fn selected(key: &str, date: &str, capture: &Value) -> Value {
    json!({"requestId":key,"slotDate":date,"sources":[{"id":capture["id"],"version":capture["version"]}],
        "result":{"facts":[{"text":"合成回顾事实","sourceIds":[capture["id"]]}],"suggestions":[],"questions":[]}})
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "同一真实MCP流程核对两日独立补记、未选原文、运行中批次与来源失效"
)]
async fn selected_reviews_preserve_the_automatic_batch_and_only_link_selected_versions() {
    let fixture = fixture().await;
    let client = connected(&fixture).await;
    let a=ok(&client,"assemble_life_capture_create",json!({"requestId":"selected-source-a","text":"合成第一日文字","recordedAt":"2026-11-30T08:00:00Z","timezone":"Asia/Shanghai"})).await;
    let b=ok(&client,"assemble_life_capture_create",json!({"requestId":"selected-source-b","text":"合成第二日文字","recordedAt":"2026-12-01T08:00:00Z","timezone":"Asia/Shanghai"})).await;
    let unselected=ok(&client,"assemble_life_capture_create",json!({"requestId":"unselected-source","text":"未选择的合成文字","recordedAt":"2026-12-01T09:00:00Z","timezone":"Asia/Shanghai"})).await;
    let running = ok(
        &client,
        "assemble_life_review_claim",
        json!({"requestId":"selected-existing-run","manual":true}),
    )
    .await;
    let running_id = &running["claim"]["review"]["id"];
    let before = ok(
        &client,
        "assemble_life_review_get",
        json!({"id":running_id}),
    )
    .await;
    let state_before: (i64, i64) =
        sqlx::query_as("SELECT sequence,processed_through FROM life_state")
            .fetch_one(&fixture.server.state.pool)
            .await
            .unwrap();
    let captures_before: Vec<(String, String)> =
        sqlx::query_as("SELECT id,data FROM life_captures ORDER BY id")
            .fetch_all(&fixture.server.state.pool)
            .await
            .unwrap();
    let first_input = selected("selected-first", "2026-11-30", &a);
    let first = ok(
        &client,
        "assemble_life_review_save_selected",
        first_input.clone(),
    )
    .await;
    assert_eq!(
        first,
        ok(
            &client,
            "assemble_life_review_save_selected",
            first_input.clone()
        )
        .await
    );
    let second = ok(
        &client,
        "assemble_life_review_save_selected",
        selected("selected-second", "2026-12-01", &b),
    )
    .await;
    assert_ne!(first["review"]["id"], second["review"]["id"]);
    assert_eq!(first["review"]["slotDate"], "2026-11-30");
    assert_eq!(second["review"]["slotDate"], "2026-12-01");
    for (saved, source) in [(&first, &a), (&second, &b)] {
        assert_eq!(saved["review"]["status"], "completed");
        assert_eq!(saved["review"]["manual"], true);
        assert_eq!(saved["proposals"], json!([]));
        assert_eq!(
            *saved,
            ok(
                &client,
                "assemble_life_review_get",
                json!({"id":saved["review"]["id"]})
            )
            .await
        );
        let sources: Vec<(String, i64)> =
            sqlx::query_as("SELECT capture_id,version FROM life_review_inputs WHERE review_id=?")
                .bind(saved["review"]["id"].as_str().unwrap())
                .fetch_all(&fixture.server.state.pool)
                .await
                .unwrap();
        assert_eq!(
            sources,
            vec![(
                source["id"].as_str().unwrap().to_owned(),
                source["version"].as_i64().unwrap()
            )]
        );
    }
    let mut changed = first_input.clone();
    changed["slotDate"] = json!("2026-11-29");
    denied(&client, "assemble_life_review_save_selected", changed).await;
    let mut stale = selected("selected-stale", "2026-12-01", &b);
    stale["sources"][0]["version"] = json!(99);
    denied(&client, "assemble_life_review_save_selected", stale).await;
    let mut outside = selected("selected-outside", "2026-12-01", &b);
    outside["result"]["facts"][0]["sourceIds"] = json!([unselected["id"]]);
    denied(&client, "assemble_life_review_save_selected", outside).await;
    assert_eq!(
        before,
        ok(
            &client,
            "assemble_life_review_get",
            json!({"id":running_id})
        )
        .await
    );
    let state_after: (i64, i64) =
        sqlx::query_as("SELECT sequence,processed_through FROM life_state")
            .fetch_one(&fixture.server.state.pool)
            .await
            .unwrap();
    assert_eq!(state_before, state_after);
    let captures_after: Vec<(String, String)> =
        sqlx::query_as("SELECT id,data FROM life_captures ORDER BY id")
            .fetch_all(&fixture.server.state.pool)
            .await
            .unwrap();
    assert_eq!(captures_before, captures_after);
    let count:i64=sqlx::query_scalar("SELECT (SELECT count(*) FROM schedules)+(SELECT count(*) FROM reminders)+(SELECT count(*) FROM life_tasks)+(SELECT count(*) FROM life_proposals)").fetch_one(&fixture.server.state.pool).await.unwrap();
    assert_eq!(count, 0);
    let review_count: i64 = sqlx::query_scalar("SELECT count(*) FROM life_reviews")
        .fetch_one(&fixture.server.state.pool)
        .await
        .unwrap();
    assert_eq!(review_count, 3);
    ok(
        &client,
        "assemble_life_capture_update",
        json!({"id":a["id"],"version":a["version"],"text":"已更正的合成第一日文字"}),
    )
    .await;
    let invalidated = ok(
        &client,
        "assemble_life_review_get",
        json!({"id":first["review"]["id"]}),
    )
    .await;
    assert_eq!(invalidated["review"]["status"], "invalidated");
    assert!(invalidated["result"].is_null());
    assert_eq!(
        second,
        ok(
            &client,
            "assemble_life_review_get",
            json!({"id":second["review"]["id"]})
        )
        .await
    );
    client.cancel().await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "同一条真实协议闭环连续核对冻结、提交与明确采纳，保留时序便于审阅"
)]
async fn text_review_requires_sources_and_explicit_proposal_acceptance() {
    let fixture = fixture().await;
    let client = connected(&fixture).await;
    let create = json!({"requestId":"capture-one","text":"今天在图书馆看书，明天想买本书。PRIVATE_LIFE_SENTINEL","recordedAt":"2026-12-01T17:00:00+08:00","timezone":"Asia/Shanghai"});
    let capture = ok(&client, "assemble_life_capture_create", create.clone()).await;
    assert_eq!(
        capture,
        ok(&client, "assemble_life_capture_create", create).await
    );
    let id = capture["id"].as_str().unwrap();
    assert_eq!(
        capture,
        ok(&client, "assemble_life_capture_get", json!({"id":id})).await
    );
    let edited = ok(&client,"assemble_life_capture_update",json!({"id":id,"version":1,"text":"今天在图书馆看书，明天想买本书。PRIVATE_LIFE_SENTINEL","occurredAt":"2026-12-01T16:00:00+08:00"})).await;
    assert_eq!(edited["version"], 2);
    denied(
        &client,
        "assemble_life_capture_update",
        json!({"id":id,"version":1,"text":"不能覆盖"}),
    )
    .await;
    let discarded = ok(&client,"assemble_life_capture_create",json!({"requestId":"capture-two","text":"误记","recordedAt":"2026-12-01T17:01:00+08:00","timezone":"Asia/Shanghai"})).await;
    let tombstone = ok(
        &client,
        "assemble_life_capture_remove",
        json!({"id":discarded["id"],"version":1}),
    )
    .await;
    assert_eq!(tombstone["text"], "");
    assert!(tombstone["deletedAt"].is_string());
    let page = ok(&client, "assemble_life_capture_list", json!({"pageSize":1})).await;
    assert!(page["nextAfter"].is_number());
    let next = ok(
        &client,
        "assemble_life_capture_list",
        json!({"after":page["nextAfter"],"through":page["through"],"pageSize":1}),
    )
    .await;
    assert!(next["items"][0]["deletedAt"].is_string());

    let claim = ok(
        &client,
        "assemble_life_review_claim",
        json!({"requestId":"manual-one","manual":true}),
    )
    .await;
    let review = &claim["claim"]["review"];
    let review_id = review["id"].as_str().unwrap();
    let fence = &claim["claim"]["lease"]["fence"];
    assert_eq!(review["manual"], true);
    denied(
        &client,
        "assemble_life_review_claim",
        json!({"requestId":"manual-one","manual":false}),
    )
    .await;
    // 冻结后新到的文字留给下一批，不能混入旧结果或被成功进度跳过。
    let late = ok(&client,"assemble_life_capture_create",json!({"requestId":"capture-late","text":"稍后补记的另一件事","recordedAt":"2026-12-01T17:02:00+08:00","timezone":"Asia/Shanghai"})).await;
    let lease = ok(
        &client,
        "assemble_life_review_heartbeat",
        json!({"id":review_id,"fence":fence}),
    )
    .await;
    assert_eq!(lease["fence"], *fence);
    let inputs = ok(
        &client,
        "assemble_life_review_inputs",
        json!({"id":review_id,"fence":fence,"pageSize":1}),
    )
    .await;
    assert_eq!(inputs["items"].as_array().unwrap().len(), 1);
    assert_eq!(inputs["items"][0]["capture"]["id"], id);
    assert_eq!(inputs["items"][0]["capture"]["version"], 2);
    let action_task = json!({"kind":"task","content":{"title":"买书","notes":null,"plannedDate":null,"dueAt":null}});
    let action_reminder = json!({"kind":"reminder","content":{"title":"买书提醒","dueAt":"2099-12-02T09:00:00+08:00"}});
    let action_schedule = json!({"kind":"schedule","content":{"title":"去图书馆","startAt":"2099-12-02T10:00:00+08:00","repeat":"none"}});
    denied(&client,"assemble_life_review_submit",json!({"id":review_id,"requestId":"invalid-result","fence":fence,"result":{"facts":[{"text":"没有来源","sourceIds":[]}],"suggestions":[],"questions":[]}})).await;
    let submit = json!({"id":review_id,"requestId":"submit-one","fence":fence,"result":{"facts":[{"text":"在图书馆看书","sourceIds":[id]}],"suggestions":[{"actionId":"task-one","sourceIds":[id],"action":action_task},{"actionId":"reminder-one","sourceIds":[id],"action":action_reminder},{"actionId":"schedule-one","sourceIds":[id],"action":action_schedule}],"questions":["想买哪本书？"]}});
    let result = ok(&client, "assemble_life_review_submit", submit.clone()).await;
    assert_eq!(
        result,
        ok(&client, "assemble_life_review_submit", submit).await
    );
    assert_eq!(result["review"]["status"], "completed");
    assert_eq!(
        ok(&client, "assemble_life_task_list", json!({})).await["items"]
            .as_array()
            .unwrap()
            .as_slice(),
        [] as [Value; 0]
    );
    let before_count: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM schedules)+(SELECT count(*) FROM reminders)",
    )
    .fetch_one(&fixture.server.state.pool)
    .await
    .unwrap();
    assert_eq!(before_count, 0, "提交推断不能创建日程或提醒");
    assert_eq!(
        result,
        ok(&client, "assemble_life_review_get", json!({"id":review_id})).await
    );
    assert_ne!(
        ok(&client, "assemble_life_review_list", json!({})).await["items"]
            .as_array()
            .unwrap()
            .as_slice(),
        [] as [Value; 0]
    );
    let proposals = result["proposals"].as_array().unwrap();
    for (index, proposal) in proposals.iter().enumerate() {
        let args = json!({"id":proposal["id"],"version":proposal["version"],"requestId":format!("decision-{index}")});
        if proposal["action"]["kind"] == "reminder" {
            let dismissed = ok(&client, "assemble_life_proposal_dismiss", args).await;
            assert_eq!(dismissed["status"], "dismissed");
        } else {
            let applied = ok(&client, "assemble_life_proposal_apply", args.clone()).await;
            assert_eq!(
                applied,
                ok(&client, "assemble_life_proposal_apply", args).await
            );
            assert_eq!(applied["proposal"]["status"], "applied");
        }
    }
    let created = ok(
        &client,
        "assemble_life_task_create",
        json!({"requestId":"explicit-task","title":"打扫房间"}),
    )
    .await;
    let updated = ok(
        &client,
        "assemble_life_task_update",
        json!({"id":created["id"],"version":created["version"],"status":"done","title":"打扫房间"}),
    )
    .await;
    assert_eq!(updated["status"], "done");
    ok(
        &client,
        "assemble_life_task_remove",
        json!({"id":updated["id"],"version":updated["version"]}),
    )
    .await;
    let claim2 = ok(
        &client,
        "assemble_life_review_claim",
        json!({"requestId":"manual-two","manual":true}),
    )
    .await;
    let inputs2 = ok(
        &client,
        "assemble_life_review_inputs",
        json!({"id":claim2["claim"]["review"]["id"],"fence":claim2["claim"]["lease"]["fence"]}),
    )
    .await;
    assert_eq!(inputs2["items"].as_array().unwrap().len(), 1);
    assert_eq!(inputs2["items"][0]["capture"]["id"], late["id"]);
    let failed = ok(&client,"assemble_life_review_fail",json!({"id":claim2["claim"]["review"]["id"],"fence":claim2["claim"]["lease"]["fence"],"errorCode":"invalidResult"})).await;
    assert_eq!(failed["status"], "failed");
    let retried = ok(
        &client,
        "assemble_life_review_retry",
        json!({"id":failed["id"],"version":failed["version"]}),
    )
    .await;
    assert_eq!(retried["status"], "queued");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn stable_requests_and_complete_queries_preserve_paging_and_staleness() {
    let fixture = fixture().await;
    let client = connected(&fixture).await;
    let schedule = json!({"requestId":"schedule-retry","title":"历史日程","start":"2020-01-02T09:00:00+08:00"});
    let first = ok(&client, "assemble_schedule_create", schedule.clone()).await;
    assert_eq!(
        first,
        ok(&client, "assemble_schedule_create", schedule).await
    );
    let refusal=denied(&client,"assemble_schedule_create",json!({"requestId":"schedule-retry","title":"不同内容","start":"2020-01-02T09:00:00+08:00"})).await;
    assert!(refusal.contains("requestId"));
    let reminder = json!({"requestId":"reminder-retry","title":"多年未处理","due":"2020-01-01T09:00:00+08:00"});
    assert_eq!(
        ok(&client, "assemble_reminder_create", reminder.clone()).await,
        ok(&client, "assemble_reminder_create", reminder).await
    );
    let query = json!({"from":"2020-01-01T00:00:00+08:00","until":"2020-01-03T00:00:00+08:00","pageSize":1});
    let page = ok(&client, "assemble_planner_query", query.clone()).await;
    assert!(page["revision"].is_string());
    assert!(page["nextCursor"].is_string());
    assert!(page["readAt"].is_string());
    let mut next_query = query.clone();
    next_query["cursor"] = page["nextCursor"].clone();
    let next = ok(&client, "assemble_planner_query", next_query.clone()).await;
    assert_eq!(page["revision"], next["revision"]);
    assert!(next["nextCursor"].is_null());
    assert_ne!(page["entries"][0], next["entries"][0]);
    let unhandled = ok(
        &client,
        "assemble_planner_unhandled",
        json!({"through":"2020-01-03T00:00:00+08:00"}),
    )
    .await;
    assert_eq!(unhandled["entries"].as_array().unwrap().len(), 1);
    assert_eq!(unhandled["entries"][0]["title"], "多年未处理");
    ok(
        &client,
        "assemble_reminder_create",
        json!({"title":"新记录","due":"2020-01-01T10:00:00+08:00"}),
    )
    .await;
    let stale = denied(&client, "assemble_planner_query", next_query).await;
    assert!(stale.contains("第一页"));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM schedules")
        .fetch_one(&fixture.server.state.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    client.cancel().await.unwrap();
}
