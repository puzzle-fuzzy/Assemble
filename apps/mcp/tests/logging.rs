//! 真正的 stdio 子进程：依赖调试日志和异常握手也不能把协议正文变成诊断。
use std::{process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

mod support;

const SENTINEL: &str = "private-mcp-title-path-token-should-not-be-logged";
const DEADLINE: Duration = Duration::from_secs(15);

fn process(level: Option<&str>) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_assemble-mcp"));
    command
        .args(["serve", "--name", "日志隔离验证"])
        .env("ASSEMBLE_MCP_ORIGIN", "http://127.0.0.1:9")
        .env_remove("RUST_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(level) = level {
        command.env("RUST_LOG", level);
    }
    command.spawn().unwrap()
}

async fn send(input: &mut ChildStdin, message: Value) {
    input
        .write_all(format!("{message}\n").as_bytes())
        .await
        .unwrap();
    input.flush().await.unwrap();
}

async fn response(output: &mut BufReader<ChildStdout>, id: &Value) -> Value {
    let mut line = String::new();
    tokio::time::timeout(DEADLINE, output.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    // 若任何诊断混到 stdout，这里就无法解码成对应的 JSON-RPC 响应。
    let response: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(&response["id"], id);
    response
}

async fn finish(mut child: Child, input: ChildStdin) -> (bool, String) {
    drop(input);
    let mut error = child.stderr.take().unwrap();
    let read = tokio::spawn(async move {
        let mut bytes = Vec::new();
        error.read_to_end(&mut bytes).await.unwrap();
        String::from_utf8(bytes).unwrap()
    });
    let status = tokio::time::timeout(DEADLINE, child.wait())
        .await
        .unwrap()
        .unwrap();
    let stderr = tokio::time::timeout(DEADLINE, read).await.unwrap().unwrap();
    assert!(
        !stderr.contains(SENTINEL),
        "protocol content entered stderr"
    );
    (status.success(), stderr)
}

#[tokio::test]
async fn debug_and_trace_do_not_log_requests_results_or_untrusted_names() {
    for level in ["debug", "trace"] {
        let mut child = process(Some(level));
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        send(
            &mut input,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-03-26","capabilities":{},
                "clientInfo":{"name":SENTINEL,"version":"1"}
            }}),
        )
        .await;
        assert!(response(&mut output, &json!(1)).await["result"].is_object());
        send(
            &mut input,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )
        .await;
        send(
            &mut input,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        )
        .await;
        assert_eq!(
            response(&mut output, &json!(2)).await["result"]["tools"]
                .as_array()
                .unwrap()
                .len(),
            61
        );
        // 参数提取就会失败，不访问系统钥匙串或真实服务。
        send(
            &mut input,
            json!({"jsonrpc":"2.0","id":SENTINEL,"method":"tools/call","params":{
                "name":"assemble_schedule_create","arguments":{
                    "title":SENTINEL,"notes":SENTINEL,"start":{},
                    "path":format!("/private/{SENTINEL}"),
                    "url":format!("https://example.test/?token={SENTINEL}")
                }
            }}),
        )
        .await;
        assert_eq!(
            response(&mut output, &json!(SENTINEL)).await["result"]["isError"],
            true
        );
        send(
            &mut input,
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{
                "name":SENTINEL,"arguments":{"token":SENTINEL}
            }}),
        )
        .await;
        assert!(response(&mut output, &json!(4)).await["error"].is_object());
        let (ok, stderr) = finish(child, input).await;
        assert!(ok);
        assert_eq!(stderr.matches("event=\"tool_started\"").count(), 2);
        assert_eq!(stderr.matches("event=\"tool_finished\"").count(), 2);
        assert!(stderr.contains("tool=\"assemble_schedule_create\""));
        assert!(stderr.contains("tool=\"unknown\""));
        assert!(stderr.contains("error_class=\"unknown_tool\""));
        for id in [1, 2] {
            assert_eq!(stderr.matches(&format!("call_id={id} ")).count(), 2);
        }
    }
}

#[tokio::test]
async fn malformed_initialization_has_only_a_fixed_error_class() {
    for level in [None, Some("debug"), Some("trace")] {
        for message in [
            format!(
                "{}\n",
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                    "name":"assemble_schedule_create","arguments":{"title":SENTINEL}
                }})
            ),
            format!("{{\"broken-{SENTINEL}\":\n"),
        ] {
            let mut child = process(level);
            let mut input = child.stdin.take().unwrap();
            input.write_all(message.as_bytes()).await.unwrap();
            input.flush().await.unwrap();
            let (ok, stderr) = finish(child, input).await;
            assert!(!ok);
            assert!(stderr.contains("class=\"initialization_failed\""));
        }
    }
}

#[derive(Clone, Default)]
struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Self;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

type Client = rmcp::service::RunningService<rmcp::RoleClient, ()>;

async fn connected(
    origin: assemble_client::ServerOrigin,
    store: std::sync::Arc<assemble_store::secret::MemorySecretStore>,
) -> Client {
    use assemble_mcp::{server, session::Session};
    use rmcp::ServiceExt;

    let assistant = server::Assistant::with_download_store(
        Session::new(origin, "隔离日志测试", store.clone()),
        store,
    );
    let (client_side, server_side) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        let (read, write) = tokio::io::split(server_side);
        let _ = server::serve_on(assistant, read, write).await;
    });
    let (read, write) = tokio::io::split(client_side);
    ().serve((read, write)).await.unwrap()
}

async fn tool(client: &Client, name: &str, arguments: Value) -> rmcp::model::CallToolResult {
    client
        .call_tool(
            rmcp::model::CallToolRequestParams::new(name.to_owned())
                .with_arguments(arguments.as_object().unwrap().clone()),
        )
        .await
        .unwrap()
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "同一全局诊断订阅器核对所有入口与成功私有正文，不能拆成并行全局订阅测试"
)]
async fn every_registered_tool_has_one_safe_paired_summary_and_results_stay_in_the_protocol() {
    use assemble_mcp::session::{Session, Stored};
    use assemble_store::secret::MemorySecretStore;
    use std::{collections::BTreeMap, sync::Arc};
    use tracing_subscriber::prelude::*;

    let capture = Capture::default();
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new("trace"))
        .with(tracing_subscriber::filter::filter_fn(|meta| {
            meta.target() == "assemble_mcp" || meta.target().starts_with("assemble_mcp::")
        }))
        .with(
            tracing_subscriber::fmt::layer()
                .json()
                .with_writer(capture.clone()),
        )
        .try_init()
        .unwrap();

    let fixture = support::fixture().await;
    let store = Arc::new(MemorySecretStore::new());
    let client = connected(fixture.server.origin.clone(), store.clone()).await;
    let listed = client.list_tools(None).await.unwrap().tools;
    assert_eq!(listed.len(), 61);
    // 每个具名工具都过同一入口；即使参数或登录失败也有摘要。本次只用内存钥匙串。
    for entry in &listed {
        let result = tool(&client, &entry.name, json!({"private-argument":SENTINEL})).await;
        assert_eq!(result.is_error, Some(true));
    }
    let logged_out = tool(&client, "assemble_planner", json!({})).await;
    assert_eq!(logged_out.is_error, Some(true));

    let device = support::register(
        &fixture.server,
        &support::browser(&fixture.server),
        'l',
        "隔离日志测试",
        support::common::USERNAME,
    )
    .await;
    let me = device.me(&device.options()).await.unwrap();
    Session::new(fixture.server.origin.clone(), "隔离日志测试", store)
        .save(&Stored {
            token: device.token.clone(),
            account: me.account,
            device: me.device,
        })
        .unwrap();
    let created = tool(
        &client,
        "assemble_schedule_create",
        json!({"title":SENTINEL,"notes":SENTINEL,"start":support::tomorrow_nine()}),
    )
    .await;
    assert_ne!(created.is_error, Some(true));
    assert!(serde_json::to_string(&created).unwrap().contains(SENTINEL));
    // 同样的敏感正文会作为正常结果返回调用方，诊断不能抄写它。
    let planner = tool(&client, "assemble_planner", json!({})).await;
    assert!(serde_json::to_string(&planner).unwrap().contains(SENTINEL));
    let captured = tool(
        &client,
        "assemble_life_capture_create",
        json!({
            "requestId":"safe-log-capture", "text":SENTINEL,
            "recordedAt":"2026-12-01T17:00:00+08:00", "timezone":"Asia/Shanghai"
        }),
    )
    .await;
    assert_ne!(captured.is_error, Some(true));
    let value: Value = serde_json::to_value(&captured).unwrap();
    let captured: Value =
        serde_json::from_str(value["content"][0]["text"].as_str().unwrap()).unwrap();
    let claim = tool(
        &client,
        "assemble_life_review_claim",
        json!({"requestId":"safe-log-review", "manual":true}),
    )
    .await;
    assert_ne!(claim.is_error, Some(true));
    let value: Value = serde_json::to_value(&claim).unwrap();
    let claim: Value = serde_json::from_str(value["content"][0]["text"].as_str().unwrap()).unwrap();
    let id = &claim["claim"]["review"]["id"];
    let fence = &claim["claim"]["lease"]["fence"];
    let inputs = tool(
        &client,
        "assemble_life_review_inputs",
        json!({"id":id,"fence":fence}),
    )
    .await;
    assert_ne!(inputs.is_error, Some(true));
    assert!(serde_json::to_string(&inputs).unwrap().contains(SENTINEL));
    let result = tool(&client, "assemble_life_review_submit", json!({
        "id":id,"fence":fence,"requestId":"safe-log-submit",
        "result":{"facts":[{"text":SENTINEL,"sourceIds":[captured["id"]]}],"suggestions":[],"questions":[]}
    })).await;
    assert_ne!(result.is_error, Some(true));
    assert!(serde_json::to_string(&result).unwrap().contains(SENTINEL));
    let selected = tool(&client, "assemble_life_review_save_selected", json!({
        "requestId":"safe-log-selected", "slotDate":"2026-12-01",
        "sources":[{"id":captured["id"],"version":captured["version"]}],
        "result":{"facts":[{"text":SENTINEL,"sourceIds":[captured["id"]]}],"suggestions":[],"questions":[]}
    })).await;
    assert_ne!(selected.is_error, Some(true));
    assert!(serde_json::to_string(&selected).unwrap().contains(SENTINEL));
    let contact = tool(
        &client,
        "assemble_planner_contact_create",
        json!({"name":SENTINEL}),
    )
    .await;
    assert_ne!(contact.is_error, Some(true));
    assert!(serde_json::to_string(&contact).unwrap().contains(SENTINEL));
    let contacts = tool(&client, "assemble_planner_contacts", json!({})).await;
    assert_ne!(contacts.is_error, Some(true));
    assert!(serde_json::to_string(&contacts).unwrap().contains(SENTINEL));
    client.cancel().await.unwrap();

    let text = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(!text.contains(SENTINEL));
    let mut calls: BTreeMap<u64, Vec<Value>> = BTreeMap::new();
    for line in text.lines() {
        let record: Value = serde_json::from_str(line).unwrap();
        let fields = &record["fields"];
        if fields["event"] == "tool_started" || fields["event"] == "tool_finished" {
            calls
                .entry(fields["call_id"].as_u64().unwrap())
                .or_default()
                .push(fields.clone());
        }
    }
    assert_eq!(calls.len(), 71);
    for pair in calls.values() {
        assert_eq!(pair.len(), 2);
        assert_eq!(pair[0]["event"], "tool_started");
        assert_eq!(pair[1]["event"], "tool_finished");
        assert_eq!(pair[0]["tool"], pair[1]["tool"]);
        assert_eq!(pair[0]["run_id"], pair[1]["run_id"]);
        assert!(pair[1]["duration_ms"].is_u64());
    }
    assert!(
        calls
            .values()
            .any(|pair| pair[1]["error_class"] == "not_signed_in")
    );
    assert_eq!(
        calls
            .values()
            .filter(|pair| pair[1]["outcome"] == "success")
            .count(),
        9
    );
}
