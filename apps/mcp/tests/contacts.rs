//! 隔离账户经真实 MCP 协议设置参与人，核对标签、版本与分页；不访问真实日程或钥匙串。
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

async fn connected(fixture: &Fixture, username: &str, seed: char) -> Client {
    let device = register(
        &fixture.server,
        &browser(&fixture.server),
        seed,
        "合成联系人测试",
        username,
    )
    .await;
    let me = device.me(&device.options()).await.unwrap();
    let store = Arc::new(MemorySecretStore::new());
    let session = Session::new(
        fixture.server.origin.clone(),
        "合成联系人测试",
        store.clone(),
    );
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
        let assistant = Assistant::with_download_store(session, store);
        let _ = server::serve_on(assistant, read, write).await;
    });
    let (read, write) = tokio::io::split(client);
    ().serve((read, write)).await.unwrap()
}

async fn invoke(client: &Client, name: &str, input: Value, expected_error: bool) -> Value {
    let result = client
        .call_tool(
            CallToolRequestParams::new(name.to_owned())
                .with_arguments(input.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    let value = serde_json::to_value(&result).unwrap();
    let text = value["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        result.is_error == Some(true),
        expected_error,
        "{name}: {text}"
    );
    serde_json::from_str(text).unwrap_or_else(|_| json!(text))
}

async fn ok(client: &Client, name: &str, input: Value) -> Value {
    invoke(client, name, input, false).await
}

async fn schedule(client: &Client, title: &str, hour: &str) -> Value {
    let created = ok(
        client,
        "assemble_schedule_create",
        json!({
            "title":title,"start":format!("2020-01-01T{hour}:00:00+08:00")
        }),
    )
    .await;
    let id = id_of(created.as_str().unwrap());
    ok(client, "assemble_schedule_get", json!({"id":id})).await
}

async fn set(client: &Client, schedule: &Value, contacts: Value) -> Value {
    ok(
        client,
        "assemble_schedule_participants_set",
        json!({
            "id":schedule["id"],"version":schedule["version"],"contactIds":contacts
        }),
    )
    .await
}

fn query(contact: &Value) -> Value {
    json!({"from":"2020-01-01T00:00:00+08:00","until":"2020-01-02T00:00:00+08:00",
        "contactId":contact["id"],"pageSize":1})
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "同一真实MCP闭环核对参与人独立、版本冲突和旧内容编辑兼容"
)]
async fn named_tools_keep_participants_separate_and_preserve_them_when_content_changes() {
    let fixture = fixture().await;
    let client = connected(&fixture, common::USERNAME, 'c').await;
    assert_eq!(
        ok(&client, "assemble_planner_contacts", json!({})).await,
        json!([])
    );
    let ting = ok(
        &client,
        "assemble_planner_contact_create",
        json!({"name":"Ting"}),
    )
    .await;
    let same = ok(
        &client,
        "assemble_planner_contact_create",
        json!({"name":"  Ting  "}),
    )
    .await;
    assert_eq!(ting, same);
    let other = ok(
        &client,
        "assemble_planner_contact_create",
        json!({"name":"合成朋友"}),
    )
    .await;
    assert_eq!(
        ok(&client, "assemble_planner_contacts", json!({}))
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let event = schedule(&client, "合成活动", "09").await;
    let assigned = set(
        &client,
        &event,
        json!([ting["id"], other["id"], ting["id"]]),
    )
    .await;
    assert_eq!(assigned["version"], 2);
    assert_eq!(assigned["contacts"].as_array().unwrap().len(), 2);
    assert_eq!(assigned["contacts"][0], ting);
    assert_eq!(assigned["contacts"][1], other);
    let stale = invoke(
        &client,
        "assemble_schedule_participants_set",
        json!({
            "id":event["id"],"version":1,"contactIds":[]
        }),
        true,
    )
    .await;
    assert!(
        stale
            .as_str()
            .unwrap()
            .contains("assemble_schedule_participants")
    );
    assert_eq!(
        ok(
            &client,
            "assemble_schedule_participants",
            json!({"id":event["id"]})
        )
        .await,
        assigned
    );
    ok(
        &client,
        "assemble_schedule_update",
        json!({
            "id":event["id"],"version":2,"changes":{"notes":"合成备注更新"}
        }),
    )
    .await;
    let full = ok(&client, "assemble_schedule_get", json!({"id":event["id"]})).await;
    assert_eq!(full["title"], "合成活动");
    assert_eq!(full["version"], 3);
    let current = ok(
        &client,
        "assemble_schedule_participants",
        json!({"id":event["id"]}),
    )
    .await;
    assert_eq!(current["contacts"], assigned["contacts"]);
    assert_eq!(current["version"], 3);
    assert_eq!(set(&client, &full, json!([])).await["contacts"], json!([]));
    assert_eq!(
        ok(&client, "assemble_planner_query", query(&ting)).await["entries"],
        json!([])
    );
    client.cancel().await.unwrap();
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "同一分页快照核对筛选、修订失效与跨账户拒绝，避免拆散前后状态"
)]
async fn contact_queries_keep_pagination_and_account_isolation_without_matching_titles() {
    let fixture = fixture().await;
    create_account(&fixture.server, "blair", "Blair").await;
    let client = connected(&fixture, common::USERNAME, 'd').await;
    let foreign = connected(&fixture, "blair", 'e').await;
    let ting = ok(
        &client,
        "assemble_planner_contact_create",
        json!({"name":"Ting"}),
    )
    .await;
    let other = ok(
        &foreign,
        "assemble_planner_contact_create",
        json!({"name":"Ting"}),
    )
    .await;
    assert_ne!(ting["id"], other["id"]);
    let a = schedule(&client, "合成活动甲", "09").await;
    let b = schedule(&client, "合成活动乙", "10").await;
    let decoy = schedule(&client, "Ting 只是标题文字", "11").await;
    set(&client, &a, json!([ting["id"]])).await;
    set(&client, &b, json!([ting["id"]])).await;
    let mut input = query(&ting);
    let first = ok(&client, "assemble_planner_query", input.clone()).await;
    assert_eq!(first["query"]["kind"], "schedule");
    assert_eq!(first["query"]["contactId"], ting["id"]);
    assert_eq!(first["entries"][0]["schedule"]["id"], a["id"]);
    assert!(first["nextCursor"].is_string());
    input["cursor"] = first["nextCursor"].clone();
    let next = ok(&client, "assemble_planner_query", input.clone()).await;
    assert_eq!(next["entries"][0]["schedule"]["id"], b["id"]);
    assert!(next["nextCursor"].is_null());
    assert_eq!(first["revision"], next["revision"]);
    let latest = ok(&client, "assemble_schedule_get", json!({"id":b["id"]})).await;
    set(&client, &latest, json!([])).await;
    let stale = invoke(&client, "assemble_planner_query", input, true).await;
    assert!(stale.as_str().unwrap().contains("第一页"));
    invoke(
        &foreign,
        "assemble_schedule_participants",
        json!({"id":a["id"]}),
        true,
    )
    .await;
    invoke(
        &foreign,
        "assemble_schedule_participants_set",
        json!({"id":a["id"],"version":2,"contactIds":[]}),
        true,
    )
    .await;
    invoke(
        &client,
        "assemble_schedule_participants_set",
        json!({
            "id":decoy["id"],"version":1,"contactIds":[other["id"]]
        }),
        true,
    )
    .await;
    let still_empty = ok(
        &client,
        "assemble_schedule_participants",
        json!({"id":decoy["id"]}),
    )
    .await;
    assert_eq!(still_empty["version"], 1);
    assert_eq!(still_empty["contacts"], json!([]));
    assert_eq!(
        ok(&foreign, "assemble_planner_contacts", json!({})).await,
        json!([other])
    );
    client.cancel().await.unwrap();
    foreign.cancel().await.unwrap();
}
