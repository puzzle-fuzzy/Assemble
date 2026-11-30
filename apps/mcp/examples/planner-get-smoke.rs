//! 按标识读取的独立进程验收：真实回环 HTTP 与 MCP 子进程，合成登录仅存在内存和私有管道。
#![cfg_attr(test, allow(clippy::pedantic))]

#[cfg(debug_assertions)]
mod probe {
    use std::io;
    use std::pin::Pin;
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};
    use std::time::Duration;

    use assemble_client::{Client, RequestOptions};
    use assemble_mcp::server::{Assistant, serve_on};
    use assemble_mcp::session::{CachedSession, Session, Stored};
    use assemble_protocol::account::Account;
    use assemble_protocol::device::{Device, NewDevice};
    use assemble_protocol::primitives::{Platform, Timestamp};
    use assemble_server::{accounts, devices, http::TestServer, planner, secrets};
    use assemble_store::secret::{MemorySecretStore, SecretString};
    use rmcp::ServiceExt;
    use rmcp::model::CallToolRequestParams;
    use rmcp::service::{RoleClient, RunningService};
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, ReadBuf};
    use tokio::process::{Child, Command};
    use tokio::time::timeout;
    use tokio_util::sync::CancellationToken;

    type Result<T> = std::result::Result<T, &'static str>;
    type Mcp = RunningService<RoleClient, ()>;
    const BUDGET: Duration = Duration::from_secs(15);
    const DAY: i64 = 86_400_000;
    const MAX_WIRE: usize = 2 * 1024 * 1024;
    const NAME: &str = "planner-get-fixture";

    #[derive(Serialize, Deserialize)]
    struct Bootstrap {
        origin: String,
        token: String,
        account: Account,
        device: Device,
    }

    struct Identity {
        stored: Stored,
        client: Client,
    }

    #[derive(Clone, Copy)]
    enum Kind {
        Schedule,
        Reminder,
    }

    impl Kind {
        fn tool(self) -> &'static str {
            match self {
                Self::Schedule => "assemble_schedule_get",
                Self::Reminder => "assemble_reminder_get",
            }
        }

        fn id(self, suffix: &str) -> String {
            let kind = match self {
                Self::Schedule => "schedule",
                Self::Reminder => "reminder",
            };
            format!("smoke-{kind}-{suffix}")
        }

        async fn expected(self, server: &TestServer, account: &str, id: &str) -> Result<Value> {
            match self {
                Self::Schedule => serde_json::to_value(
                    planner::schedules::load(&server.state.pool, account, id)
                        .await
                        .map_err(|_| "FIXTURE_SCHEDULE_LOAD")?
                        .view(),
                ),
                Self::Reminder => serde_json::to_value(
                    planner::reminders::load(&server.state.pool, account, id)
                        .await
                        .map_err(|_| "FIXTURE_REMINDER_LOAD")?
                        .view(),
                ),
            }
            .map_err(|_| "FIXTURE_RESOURCE_ENCODING")
        }
    }

    async fn identity(server: &TestServer, name: &str) -> Result<Identity> {
        let password = secrets::random_token().map_err(|_| "FIXTURE_PASSWORD")?;
        let account = accounts::create(&server.state.pool, name, name, password)
            .await
            .map_err(|_| "FIXTURE_ACCOUNT")?;
        let token = secrets::random_token().map_err(|_| "FIXTURE_TOKEN")?;
        let device = devices::register(
            &server.state.pool,
            &account.id,
            &NewDevice {
                name: NAME.into(),
                platform: Platform::Macos,
            },
            &secrets::token_digest(token.expose()),
        )
        .await
        .map_err(|_| "FIXTURE_DEVICE")?;
        let client = Client::new(server.origin.clone()).map_err(|_| "FIXTURE_CLIENT")?;
        client.set_bearer(Some(token.clone()));
        Ok(Identity {
            stored: Stored {
                token,
                account: account.public(),
                device: devices::to_device(device, false),
            },
            client,
        })
    }

    async fn seed(server: &TestServer, owner: &Identity, other: &Identity) -> Result<()> {
        let now = Timestamp::now().as_millis();
        let old = now - 45 * DAY;
        let future = now + 5 * DAY;
        let notes = "仅用于隔离验收的完整长备注；".repeat(80);
        let mut tx = server
            .state
            .pool
            .begin()
            .await
            .map_err(|_| "FIXTURE_BEGIN")?;
        // 固定 SQL 仅填充本次临时库；不改结构，也不让 501 次写入事件成为验收瓶颈。
        sqlx::query("WITH RECURSIVE seq(n) AS (VALUES(0) UNION ALL SELECT n + 1 FROM seq WHERE n < 500) \
            INSERT INTO schedules (id,account_id,title,location_label,location_address,start_at,end_at,repeat,repeat_until,notes,status,version,created_by,created_at,updated_at) \
            SELECT printf('smoke-schedule-%03d',n),?,'fixture schedule','门口','隔离街道 42 号',?+n*1000,?+n*1000+3600000,'weekly',?,?, 'upcoming',1,'fixture',?,? FROM seq")
            .bind(&owner.stored.account.id).bind(future).bind(future).bind(future + 21 * DAY)
            .bind(&notes).bind(old).bind(old).execute(&mut *tx).await.map_err(|_| "FIXTURE_SCHEDULES")?;
        sqlx::query("WITH RECURSIVE seq(n) AS (VALUES(0) UNION ALL SELECT n + 1 FROM seq WHERE n < 500) \
            INSERT INTO reminders (id,account_id,title,due_at,notes,status,version,created_by,created_at,updated_at) \
            SELECT printf('smoke-reminder-%03d',n),?,'fixture reminder',?+n*1000,?,'scheduled',1,'fixture',?,? FROM seq")
            .bind(&owner.stored.account.id).bind(future).bind(&notes).bind(old).bind(old)
            .execute(&mut *tx).await.map_err(|_| "FIXTURE_REMINDERS")?;
        for (suffix, account, title) in [
            ("history", &owner.stored.account.id, "fixture history"),
            (
                "foreign",
                &other.stored.account.id,
                "foreign-private-fixture-title",
            ),
        ] {
            sqlx::query("INSERT INTO schedules (id,account_id,title,location_label,location_address,start_at,end_at,repeat,repeat_until,remind_before,notes,status,version,created_by,created_at,updated_at) \
                VALUES (?,?,?,'门口','隔离街道 42 号',?,?,'weekly',?,90,?,'done',7,'fixture',?,?)")
                .bind(Kind::Schedule.id(suffix)).bind(account).bind(title).bind(old).bind(old + 3_600_000)
                .bind(old + 14 * DAY).bind(&notes).bind(old).bind(old).execute(&mut *tx).await.map_err(|_| "FIXTURE_HISTORY_SCHEDULE")?;
            sqlx::query("INSERT INTO reminders (id,account_id,title,due_at,notes,status,version,created_by,created_at,updated_at) VALUES (?,?,?,?,?,'dismissed',7,'fixture',?,?)")
                .bind(Kind::Reminder.id(suffix)).bind(account).bind(title).bind(old).bind(&notes).bind(old).bind(old)
                .execute(&mut *tx).await.map_err(|_| "FIXTURE_HISTORY_REMINDER")?;
        }
        tx.commit().await.map_err(|_| "FIXTURE_COMMIT")
    }

    #[derive(Default)]
    struct Capture {
        bytes: Vec<u8>,
        overflow: bool,
    }

    struct Observed<R> {
        input: R,
        capture: Arc<Mutex<Capture>>,
    }

    impl<R: AsyncRead + Unpin> AsyncRead for Observed<R> {
        fn poll_read(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            let this = self.get_mut();
            let before = buffer.filled().len();
            let result = Pin::new(&mut this.input).poll_read(cx, buffer);
            if let Poll::Ready(Ok(())) = &result {
                let mut capture = this
                    .capture
                    .lock()
                    .map_err(|_| io::Error::other("wire capture unavailable"))?;
                let fresh = &buffer.filled()[before..];
                if capture.bytes.len() + fresh.len() <= MAX_WIRE {
                    capture.bytes.extend_from_slice(fresh);
                } else {
                    capture.overflow = true;
                }
            }
            result
        }
    }

    fn private_wire(capture: &Arc<Mutex<Capture>>, tokens: &[&SecretString]) -> Result<()> {
        let mut captured = capture.lock().map_err(|_| "WIRE_CAPTURE_UNAVAILABLE")?;
        let clean = !captured.overflow
            && !tokens.iter().any(|token| {
                captured
                    .bytes
                    .windows(token.expose().len())
                    .any(|part| part == token.expose().as_bytes())
            })
            && !captured
                .bytes
                .windows(b"assemble.mcp-session:".len())
                .any(|part| part == b"assemble.mcp-session:")
            && !captured
                .bytes
                .windows(b"foreign-private-fixture-title".len())
                .any(|part| part == b"foreign-private-fixture-title");
        captured.bytes.fill(0);
        captured.bytes.clear();
        if clean {
            Ok(())
        } else {
            Err("MCP_WIRE_PRIVACY")
        }
    }

    async fn call(client: &Mcp, kind: Kind, id: &str) -> Result<(bool, String)> {
        let result = timeout(
            BUDGET,
            client.call_tool(
                CallToolRequestParams::new(kind.tool()).with_arguments(
                    json!({"id": id})
                        .as_object()
                        .ok_or("TOOL_ARGUMENTS")?
                        .clone(),
                ),
            ),
        )
        .await
        .map_err(|_| "MCP_CALL_TIMEOUT")?
        .map_err(|_| "MCP_CALL")?;
        let value = serde_json::to_value(&result).map_err(|_| "MCP_RESULT_ENCODING")?;
        let text = value["content"]
            .as_array()
            .ok_or("MCP_CONTENT")?
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        Ok((result.is_error.unwrap_or(false), text))
    }

    async fn checks(server: &TestServer, owner: &Identity, client: &Mcp) -> Result<()> {
        let tools = timeout(BUDGET, client.list_tools(None))
            .await
            .map_err(|_| "MCP_LIST_TIMEOUT")?
            .map_err(|_| "MCP_LIST")?;
        for kind in [Kind::Schedule, Kind::Reminder] {
            if !tools.tools.iter().any(|tool| tool.name == kind.tool()) {
                return Err("GET_TOOL_MISSING");
            }
        }
        let cancel = CancellationToken::new();
        let listing = owner
            .client
            .planner(&RequestOptions::new(&cancel))
            .await
            .map_err(|_| "HTTP_PLANNER")?;
        if listing.schedules.len() != 500
            || listing.reminders.len() != 500
            || listing.schedules.iter().any(|item| {
                item.id == Kind::Schedule.id("500") || item.id == Kind::Schedule.id("history")
            })
            || listing.reminders.iter().any(|item| {
                item.id == Kind::Reminder.id("500") || item.id == Kind::Reminder.id("history")
            })
        {
            return Err("FIXTURE_MUST_PROVE_LISTING_TRUNCATION");
        }
        for kind in [Kind::Schedule, Kind::Reminder] {
            for suffix in ["history", "500"] {
                let id = kind.id(suffix);
                let expected = kind.expected(server, &owner.stored.account.id, &id).await?;
                let (error, body) = call(client, kind, &id).await?;
                let actual: Value =
                    serde_json::from_str(&body).map_err(|_| "GET_MUST_RETURN_FULL_JSON")?;
                if error || actual != expected {
                    return Err("GET_RESOURCE_MISMATCH");
                }
            }
            let missing = call(client, kind, "smoke-never-created").await?;
            let foreign = call(client, kind, &kind.id("foreign")).await?;
            if !missing.0 || missing != foreign {
                return Err("GET_OWNERSHIP_DISCLOSURE");
            }
        }
        Ok(())
    }

    async fn stop_child(child: &mut Child) -> Result<()> {
        match timeout(Duration::from_secs(3), child.wait()).await {
            Ok(Ok(status)) if status.success() => Ok(()),
            Ok(_) => Err("MCP_CHILD_EXIT"),
            Err(_) => {
                timeout(BUDGET, child.kill())
                    .await
                    .map_err(|_| "MCP_CHILD_KILL_TIMEOUT")?
                    .map_err(|_| "MCP_CHILD_KILL")?;
                Err("MCP_CHILD_DID_NOT_EXIT")
            }
        }
    }

    async fn process(server: &TestServer, owner: &Identity, other: &Identity) -> Result<()> {
        let executable = std::env::current_exe().map_err(|_| "FIXTURE_EXECUTABLE")?;
        let mut child = Command::new(executable)
            .arg("--fixture-stdio")
            .env_clear()
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "MCP_CHILD_START")?;
        let stdout_capture = Arc::new(Mutex::new(Capture::default()));
        let stderr_capture = Arc::new(Mutex::new(Capture::default()));
        let Some(stderr) = child.stderr.take() else {
            let _ = timeout(BUDGET, child.kill()).await;
            return Err("MCP_CHILD_STDERR");
        };
        let mut stderr = Observed {
            input: stderr,
            capture: Arc::clone(&stderr_capture),
        };
        let stderr_task =
            tokio::spawn(async move { tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await });
        let result = timeout(Duration::from_secs(60), async {
            let mut input = child.stdin.take().ok_or("MCP_CHILD_STDIN")?;
            let mut bootstrap = serde_json::to_vec(&Bootstrap {
                origin: server.origin.as_str().into(),
                token: owner.stored.token.expose().into(),
                account: owner.stored.account.clone(),
                device: owner.stored.device.clone(),
            })
            .map_err(|_| "FIXTURE_BOOTSTRAP_ENCODING")?;
            bootstrap.push(b'\n');
            let written = input.write_all(&bootstrap).await;
            bootstrap.fill(0);
            written.map_err(|_| "FIXTURE_BOOTSTRAP_WRITE")?;
            let output = Observed {
                input: child.stdout.take().ok_or("MCP_CHILD_STDOUT")?,
                capture: Arc::clone(&stdout_capture),
            };
            let client = timeout(BUDGET, ().serve((output, input)))
                .await
                .map_err(|_| "MCP_HANDSHAKE_TIMEOUT")?
                .map_err(|_| "MCP_HANDSHAKE")?;
            let result = checks(server, owner, &client).await;
            let stopped = timeout(BUDGET, client.cancel())
                .await
                .map_err(|_| "MCP_CANCEL_TIMEOUT")?
                .map_err(|_| "MCP_CANCEL");
            result.and(stopped)
        })
        .await
        .map_err(|_| "MCP_PROCESS_TIMEOUT")
        .and_then(std::convert::identity);
        // 成功和失败都先等自己创建的子进程退出；外层随后显式停止服务和删除临时目录。
        let stopped = stop_child(&mut child).await;
        let drained = timeout(BUDGET, stderr_task)
            .await
            .map_err(|_| "MCP_STDERR_TIMEOUT")?
            .map_err(|_| "MCP_STDERR_TASK")?
            .map_err(|_| "MCP_STDERR_READ");
        let tokens = [&owner.stored.token, &other.stored.token];
        let stdout_private = private_wire(&stdout_capture, &tokens);
        let stderr_private = private_wire(&stderr_capture, &tokens);
        result
            .and(stopped)
            .and(drained)
            .and(stdout_private)
            .and(stderr_private)
    }

    pub async fn parent() -> Result<()> {
        let directory = tempfile::tempdir().map_err(|_| "FIXTURE_DIRECTORY")?;
        let mut server = TestServer::start_default(directory.path())
            .await
            .map_err(|_| "FIXTURE_SERVER")?;
        let result = async {
            let owner = identity(&server, "getsmokeowner").await?;
            let other = identity(&server, "getsmokeother").await?;
            seed(&server, &owner, &other).await?;
            process(&server, &owner, &other).await
        }
        .await;
        server.stop().await;
        server.state.pool.close().await;
        let removed = directory.close().map_err(|_| "FIXTURE_DIRECTORY_REMOVE");
        result.and(removed)
    }

    pub async fn child() -> Result<()> {
        let mut input = tokio::io::BufReader::new(tokio::io::stdin());
        let mut bytes = Vec::new();
        timeout(BUDGET, async {
            loop {
                let available = input
                    .fill_buf()
                    .await
                    .map_err(|_| "FIXTURE_BOOTSTRAP_READ")?;
                if available.is_empty() {
                    return Err("FIXTURE_BOOTSTRAP_EOF");
                }
                let newline = available.iter().position(|byte| *byte == b'\n');
                let length = newline.map_or(available.len(), |at| at + 1);
                if bytes.len() + length > 64 * 1024 {
                    return Err("FIXTURE_BOOTSTRAP_LIMIT");
                }
                bytes.extend_from_slice(&available[..length]);
                input.consume(length);
                if newline.is_some() {
                    return Ok(());
                }
            }
        })
        .await
        .map_err(|_| "FIXTURE_BOOTSTRAP_TIMEOUT")??;
        let bootstrap = serde_json::from_slice::<Bootstrap>(&bytes);
        bytes.fill(0);
        let bootstrap = bootstrap.map_err(|_| "FIXTURE_BOOTSTRAP_SHAPE")?;
        if !bootstrap
            .origin
            .strip_prefix("http://127.0.0.1:")
            .is_some_and(|port| port.parse::<u16>().is_ok_and(|port| port != 0))
        {
            return Err("FIXTURE_LOOPBACK_ONLY");
        }
        let origin = bootstrap.origin.parse().map_err(|_| "FIXTURE_ORIGIN")?;
        let store = Arc::new(MemorySecretStore::new());
        let session = Session::new(origin, NAME, store.clone());
        session
            .save(&Stored {
                token: SecretString::new(bootstrap.token),
                account: bootstrap.account,
                device: bootstrap.device,
            })
            .map_err(|_| "FIXTURE_MEMORY_SESSION")?;
        // new() 会初始化系统下载凭据存储；这里两个存储都明确指定内存版本。
        let assistant = Assistant::with_download_store(CachedSession::new(session), store);
        timeout(
            Duration::from_secs(75),
            serve_on(assistant, input, tokio::io::stdout()),
        )
        .await
        .map_err(|_| "FIXTURE_STDIO_TIMEOUT")?
        .map_err(|_| "FIXTURE_STDIO")?;
        Ok(())
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(not(debug_assertions))]
    {
        eprintln!("planner-get-smoke requires a debug fixture build");
        std::process::ExitCode::FAILURE
    }
    #[cfg(debug_assertions)]
    {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let child = arguments.as_slice() == ["--fixture-stdio"];
        if !arguments.is_empty() && !child {
            eprintln!("usage: planner-get-smoke");
            return std::process::ExitCode::FAILURE;
        }
        let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
        else {
            eprintln!("planner-get-smoke failed: FIXTURE_RUNTIME");
            return std::process::ExitCode::FAILURE;
        };
        let result = runtime.block_on(async {
            if child {
                probe::child().await
            } else {
                probe::parent().await
            }
        });
        match result {
            Ok(()) => {
                if !child {
                    println!(
                        "{{\"scope\":\"loopback-server-and-fixture-mcp-child\",\"checks\":[\"named-tools\",\"historical-full-json\",\"beyond-500-full-json\",\"ownership-nondisclosure\",\"stdio-privacy\"],\"cleanedUp\":true}}"
                    );
                }
                std::process::ExitCode::SUCCESS
            }
            Err(stage) => {
                eprintln!("planner-get-smoke failed: {stage}");
                std::process::ExitCode::FAILURE
            }
        }
    }
}
